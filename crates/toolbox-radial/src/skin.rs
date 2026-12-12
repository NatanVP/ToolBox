//! Desenho pelo tema: menu, botão de voltar, pílulas e animação de abertura.
//!
//! O estilo de anel `slices` é o visual original (fatias na coroa, ícone e rótulo empilhados) e
//! segue o mesmo desenho de antes, só com as cores, a fonte e a duração vindas do tema: o tema
//! padrão sai idêntico ao de antes dos temas. Os outros estilos usam a geometria do canvas de
//! estilos, encolhida para o tile do menu (os itens num círculo de [`ITEM_RADIUS`]).
//!
//! A animação é função pura do tempo: desde a abertura ([`Skin::render_menu`]) ou desde o
//! começo do fechamento ([`Skin::render_menu_closing`]). Quem integra redesenha a cada frame
//! callback enquanto [`Skin::menu_animating`] disser que o quadro muda e para depois disso.
//! Os movimentos vêm da versão de animação do tema ([`crate::motion`], fiel ao `anim.py` do
//! canvas da Fase 5): abertura, fechamento, foco cíclico, seleção (com a onda), loop com o
//! menu aberto ([`crate::ambient`]) e entrada da pílula. O estilo `slices` segue os mesmos
//! movimentos quando o tema tem versões próprias; sem elas, mantém a abertura original e fecha
//! fazendo o caminho inverso dela (foco e seleção valem nos dois casos).
use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, PixmapMut, Point, Rect,
    Stroke, StrokeDash, Transform,
};
use toolbox_core::menu::Highlight;
use toolbox_core::theme::{
    BackdropMode, BorderSides, CloseMotion, ItemShape, LabelContent, LabelPosition, MessageTokens,
    MotionVariant, OpenMotion, PillIndicator, ResolvedMotion, Rgba, RingStyle, Theme, ThemeMotion,
    VariantLetter,
};

use crate::ambient::{self, LoopCtx};
use crate::backdrops::{self, BackdropCtx, ItemGeom};
use crate::motion::{
    self, ANIM_K, Ambient, Clip, Filter, Look, Looks, Moment, Phase, Region, Timeline, Xf,
};
use crate::{
    Face, PILL_HEIGHT, PILL_MAX_TEXT, PILL_NOTICE_MAX_TEXT, PILL_PAD, PILL_SPIN_RADIUS, RadialIcon,
    RadialLayout, blit_line, default_face, draw_icon, draw_text_face, face_for, fit_line, glyphs,
    text_width,
};

/// Raio do círculo dos itens (estilos fora de `slices`), em px na escala 1. No canvas é 180 px
/// num quadro de 600; aqui cabe no tile de 392 com o item em foco, a sombra e o rótulo.
pub(crate) const ITEM_RADIUS: f32 = 124.0;
/// Fator do canvas para o menu: medidas do canvas (deslocamentos de animação, margens) × isto.
pub(crate) const CANVAS_K: f32 = ITEM_RADIUS / 180.0;
/// Quanto o disco ou o painel passa do círculo dos itens, no mínimo (55 px no canvas); cresce
/// para caber o item e o rótulo de baixo.
const PLATE_MARGIN: f32 = 38.0;
/// Quanto as barras da cruz passam do círculo dos itens (50 px no canvas).
const CROSS_MARGIN: f32 = 34.0;
/// Lado do botão de voltar dos temas (cabe no furo de raio 44 do anel).
const BACK_SIZE: f32 = 76.0;
/// Pontos do estilo `dots` (um a cada 10°).
const RING_DOTS: usize = 36;
/// Espaço entre o indicador e o rótulo da pílula.
const PILL_GAP: f32 = 10.0;
/// Fração da volta coberta pelo arco da pílula.
const PILL_ARC: f32 = 0.3;
/// Espessura do anel claro em volta da amostra de cor do conta-gotas.
const PILL_SWATCH_RING: f32 = 2.0;
/// Indicador `wave`: alturas das 7 barras do canvas (px), largura e espaço.
const WAVE_HEIGHTS: [f32; 7] = [6.0, 12.0, 18.0, 10.0, 14.0, 7.0, 11.0];
const WAVE_BAR_W: f32 = 3.0;
const WAVE_GAP: f32 = 2.0;
/// Caixa de descrição: largura máxima do texto (px lógicos), linhas, margem vertical,
/// entrelinha (× tamanho do texto) e maior raio dos cantos.
const DESCRIPTION_MAX_TEXT: f32 = 240.0;
const DESCRIPTION_MAX_LINES: usize = 3;
const DESCRIPTION_PAD_Y: f32 = 8.0;
const DESCRIPTION_LEADING: f32 = 1.3;
const DESCRIPTION_RADIUS_MAX: f32 = 12.0;
/// Indicador `progress` (`[████░░░░]`): blocos, largura e espaço.
const PROGRESS_BLOCKS: usize = 8;
const PROGRESS_W: f32 = 4.0;
const PROGRESS_GAP: f32 = 1.0;

/// Os rótulos e a imagem de um cartão já escolhido para o quadro atual.
pub struct ThumbnailCard<'a> {
    pub title: &'a str,
    pub app: &'a str,
    pub image: Option<tiny_skia::PixmapRef<'a>>,
    pub icon: Option<&'a RadialIcon>,
}

impl std::fmt::Debug for ThumbnailCard<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThumbnailCard").finish_non_exhaustive()
    }
}

/// Tema pronto para desenhar: os tokens e as fontes que eles citam, já carregadas.
///
/// Montar um `Skin` lê as fontes (alguns ms): faça na troca de tema, não ao abrir o menu. As
/// fontes ficam na memória enquanto o `Skin` viver; família desconhecida cai na fonte padrão.
/// O centro só desenha a seta de voltar, então `center.font` não é carregada.
#[derive(Debug, Clone)]
pub struct Skin {
    theme: Theme,
    /// Abertura e fechamento da versão de animação do tema, já no tempo e na amplitude
    /// escolhidos.
    timeline: Timeline,
    /// Foco, seleção, loop e pílula da versão, no mesmo tempo e na mesma amplitude.
    ambient: Ambient,
    /// Escala do tempo, amplitude e loop ligado: guardados para remontar a linha do tempo.
    time_scale: f32,
    amplitude: f32,
    ambient_on: bool,
    /// Estilo `slices` sem versões próprias: mantém a abertura original.
    legacy_classic: bool,
    base: Option<Face>,
    label: Option<Face>,
    pill: Option<Face>,
    badge: Option<Face>,
    /// Destaque próprio de cada item do nível a desenhar ([`Skin::set_highlights`]).
    highlights: Vec<Highlight>,
    /// Selo próprio de cada item (ex.: contagem de janelas no seletor radial).
    item_badges: Vec<Option<String>>,
    /// Visual próprio de cada item ([`Skin::set_item_looks`]): o recebido, para comparar, e
    /// o já montado sobre este tema.
    item_sources: Vec<Option<Arc<ItemLook>>>,
    item_looks: Vec<Option<ItemLook>>,
    /// O quadro do menu sai sem o fundo do tema ([`Skin::set_backdrop_apart`]).
    backdrop_apart: bool,
    /// Modo e versão do fundo ([`Skin::set_backdrop`]).
    backdrop_mode: BackdropMode,
    backdrop_letter: VariantLetter,
    /// Item que acabou de confirmar uma ação sem fechar o menu (ex.: volume): índice e ms
    /// desde o acionamento ([`Skin::set_pulse`]).
    pulse: Option<(usize, f32)>,
    /// Camadas e rascunhos reaproveitados entre quadros. `RefCell` porque o desenho recebe
    /// `&self`; só a thread do overlay desenha com um `Skin`, nunca duas ao mesmo tempo.
    scratch: RefCell<Scratch>,
}

/// O visual de pílula de um tema, para um item do menu com tema próprio
/// ([`Skin::set_item_looks`]): os tokens e as fontes do rótulo e do selo, já carregadas.
#[derive(Debug, Clone)]
pub struct ItemLook {
    theme: Theme,
    label: Option<Face>,
    badge: Option<Face>,
}

impl ItemLook {
    /// Carrega as fontes do rótulo e do selo de `theme` (as já abertas são reaproveitadas).
    pub fn new(theme: Theme) -> Self {
        let weight = theme.font.weight;
        let base = face_for(&theme.font.family, weight).or_else(default_face);
        let own = |family: &Option<String>| {
            family
                .as_deref()
                .and_then(|f| face_for(f, weight))
                .or_else(|| base.clone())
        };
        Self {
            label: own(&theme.label.font),
            badge: own(&theme.item.badge.font),
            theme,
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Este visual por cima do tema do nível: pílula, foco, ícones e rótulo do tema do item;
    /// as medidas que posicionam o item (tamanho da pílula e do ícone, lugar e tamanho do
    /// rótulo) ficam com o nível, para o anel e o fundo continuarem alinhados.
    fn over(&self, level: &Theme) -> Self {
        let own = &self.theme;
        let mut theme = level.clone();
        theme.item = own.item.clone();
        theme.item.size = level.item.size;
        theme.item.icon_size = level.item.icon_size;
        theme.item_focus = own.item_focus.clone();
        theme.icons = own.icons;
        theme.label = own.label.clone();
        theme.label.position = level.label.position;
        theme.label.size = level.label.size;
        Self {
            theme,
            label: self.label.clone(),
            badge: self.badge.clone(),
        }
    }
}

/// O que o desenho guarda entre quadros para não alocar nem redesenhar o que não mudou.
#[derive(Debug, Clone, Default)]
struct Scratch {
    /// Camada do filtro de um item ([`Skin::draw_filtered`]), do tamanho do quadro.
    filter: Option<tiny_skia::Pixmap>,
    /// Cópia do quadro da pílula durante a entrada ([`Skin::pill_entry`]).
    pill: Option<tiny_skia::Pixmap>,
    /// Camadas do menu aberto e parado ([`Skin::still_menu`]).
    still: Option<StillLayers>,
}

/// Menu aberto e parado em camadas: o que fica por baixo do loop, o que fica entre o loop e o
/// item em foco, e o que fica por cima de tudo. Só o loop e o item em foco mudam por quadro.
#[derive(Debug, Clone)]
struct StillLayers {
    /// Tamanho do quadro e medidas do menu: o fundo só muda com eles.
    base: StillBase,
    /// Fundo do tema (`draw_backdrop`), por baixo do loop.
    backdrop: tiny_skia::Pixmap,
    /// O que `body` e `top` mostram agora (`None`: ainda nada).
    key: Option<StillKey>,
    /// Anel (com o setor em foco) e itens fora de foco, e a caixa que eles ocupam.
    body: tiny_skia::Pixmap,
    body_region: Option<Region>,
    /// Botão de voltar (só nas gavetas), por cima do item em foco, e a caixa dele.
    top: tiny_skia::Pixmap,
    top_region: Option<Region>,
    /// O que vai atrás da pílula em foco (versões por pílula), a caixa que ocupa e o que ela
    /// mostra: refeita só quando o foco, o movimento dele ou a opacidade mudam. Criada na
    /// primeira vez que há o que guardar.
    focus_shadow: Option<tiny_skia::Pixmap>,
    focus_shadow_region: Option<Region>,
    focus_shadow_key: Option<FocusShadowKey>,
    /// A chave do quadro anterior: a camada só é montada quando ela se repete. Com o foco
    /// animado (breathe, jelly…), a sombra muda a cada quadro e vai direto, sem camada.
    focus_shadow_last: Option<FocusShadowKey>,
    /// O fundo com as sombras paradas das pílulas fora de foco já por cima
    /// ([`Skin::shadows_in_ground`]): o quadro copia esta camada, sem misturar as sombras de
    /// novo (as semitransparentes, como a sombra longa, pesam na mistura).
    ground: Option<tiny_skia::Pixmap>,
}

/// A pílula em foco, a transformação (sx, ky, kx, sy, tx, ty) e a opacidade dela, em bits.
type FocusShadowKey = (usize, [u32; 7]);

fn focus_shadow_key(index: usize, t: Transform, alpha: f32) -> FocusShadowKey {
    let v = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty, alpha];
    (index, v.map(f32::to_bits))
}

/// Tamanho do quadro e o `RadialLayout` (centro, raios, número de itens e escala), em bits.
type StillBase = ((u32, u32), [u32; 6]);

fn still_base(pix: &PixmapMut, layout: &RadialLayout) -> StillBase {
    (
        (pix.width(), pix.height()),
        [
            layout.center.0.to_bits(),
            layout.center.1.to_bits(),
            layout.inner_radius.to_bits(),
            layout.outer_radius.to_bits(),
            layout.n_items as u32,
            layout.scale.to_bits(),
        ],
    )
}

/// O que as camadas do anel, dos itens e do botão de voltar mostram, além de `StillBase`.
/// Tema, tempo e amplitude não entram: trocar de tema monta outro `Skin` (com camadas novas), e o
/// menu parado não depende deles.
#[derive(Debug, Clone, PartialEq)]
struct StillKey {
    hovered: Option<usize>,
    back: Option<bool>,
    /// Hash dos rótulos.
    labels: u64,
    /// Identidade de cada ícone: endereço do ícone e dos pixels, e o tamanho. Quem chama
    /// guarda os ícones prontos entre quadros (o mesmo endereço é o mesmo ícone); um ícone
    /// que chega depois (de `None` para `Some`) troca a chave.
    icons: Vec<Option<(usize, usize, u32, u32)>>,
}

impl StillKey {
    fn new(
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
    ) -> StillKey {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        labels.hash(&mut hasher);
        StillKey {
            hovered,
            back,
            labels: hasher.finish(),
            icons: icons
                .iter()
                .map(|icon| {
                    icon.map(|i| {
                        (
                            std::ptr::from_ref(i) as usize,
                            i.rgba.as_ptr() as usize,
                            i.width,
                            i.height,
                        )
                    })
                })
                .collect(),
        }
    }
}

/// Caixa dos pixels não transparentes de `p` (`None`: vazio).
fn content_region(p: &tiny_skia::Pixmap) -> Option<Region> {
    let w = p.width() as usize;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (y, row) in p.data().chunks_exact(w * 4).enumerate() {
        let pixels = row.as_chunks::<4>().0;
        let Some(first) = pixels.iter().position(|px| px[3] > 0) else {
            continue;
        };
        let last = pixels.iter().rposition(|px| px[3] > 0).unwrap_or(first);
        x0 = x0.min(first);
        x1 = x1.max(last + 1);
        y0 = y0.min(y);
        y1 = y + 1;
    }
    (x0 < x1).then_some(Region { x0, y0, x1, y1 })
}

/// Compõe `src` sobre `dst` (do mesmo tamanho) na região: pixel transparente não muda nada,
/// opaco é copiado, o resto mistura como [`motion::over`].
fn over_region(dst: &mut [u8], src: &[u8], width: usize, r: Region) {
    for y in r.y0..r.y1 {
        let (a, b) = ((y * width + r.x0) * 4, (y * width + r.x1) * 4);
        let src = src[a..b].as_chunks::<4>().0;
        for (d, s) in dst[a..b].as_chunks_mut::<4>().0.iter_mut().zip(src) {
            match s[3] {
                0 => {}
                255 => *d = *s,
                _ => motion::over(d, *s),
            }
        }
    }
}

/// Pixmap de `w`×`h` em `slot`, reaproveitado se já tiver esse tamanho.
fn reuse(slot: &mut Option<tiny_skia::Pixmap>, w: u32, h: u32) -> Option<&mut tiny_skia::Pixmap> {
    if slot
        .as_ref()
        .is_none_or(|p| p.width() != w || p.height() != h)
    {
        *slot = tiny_skia::Pixmap::new(w, h);
    }
    slot.as_mut()
}

/// Progresso do menu: fração da abertura do tema padrão (API antiga), milissegundos desde a
/// abertura ou desde o começo do fechamento.
#[derive(Debug, Clone, Copy)]
enum Progress {
    Fraction(f32),
    Millis(f32),
    Closing(f32),
}

/// Instante de um quadro do menu vivo ([`Skin::render_menu_frame`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MenuFrame {
    /// Milissegundos desde a abertura (o loop conta daqui).
    pub since_open_ms: f32,
    /// Milissegundos desde que o item em foco ganhou o foco (o ciclo do foco conta daqui). No
    /// fechamento, o valor do instante em que o menu fechou (o foco congela ali).
    pub since_focus_ms: f32,
    /// Fechando: milissegundos desde o começo do fechamento.
    pub closing_ms: Option<f32>,
    /// O item em foco foi escolhido: a seleção (e a onda) anima no fechamento.
    pub chosen: bool,
}

/// Sombra interna do prato ([`Skin::inset_shade`]): cor, opacidade e a regra de
/// preenchimento da forma (par-ímpar quando ela tem furo).
#[derive(Debug, Clone, Copy)]
struct Shade {
    color: Rgba,
    alpha: f32,
    rule: FillRule,
}

/// Um item a desenhar com os movimentos da versão ([`Skin::moved_item`]).
#[derive(Debug, Clone, Copy)]
struct MovedItem {
    index: usize,
    /// Alvos em volta do centro (`outer`) e no lugar (`inner`).
    looks: (Look, Look),
    /// Transformação e opacidade do menu inteiro.
    menu: (Transform, f32),
    hovered: Option<usize>,
    live: Option<Live>,
}

/// Foco, seleção e loop de um quadro, já em tempos.
#[derive(Debug, Clone, Copy)]
struct Live {
    focus_ms: f32,
    /// Instante do loop (só com o menu aberto e parado).
    loop_ms: Option<f32>,
    /// Instante da seleção (fechando depois de uma escolha).
    select_ms: Option<f32>,
}

/// Intensidade válida: inválida (ou negativa) vale 1.
fn valid_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale >= 0.0 {
        scale
    } else {
        1.0
    }
}

/// Os seis momentos do tema. Tema já validado sempre resolve; se não, a versão única do
/// `[animation]` antigo.
fn resolved(theme: &Theme) -> Option<ResolvedMotion> {
    let a = &theme.animation;
    theme.resolved_motion().ok().or_else(|| {
        ThemeMotion {
            variants: vec![MotionVariant::from_legacy(a)],
            ..ThemeMotion::default()
        }
        .resolve(a)
        .ok()
    })
}

/// O tema só tem a versão montada do `[animation]` antigo (nenhum `[[motion.variant]]`).
fn legacy_motion(theme: &Theme) -> bool {
    match theme.motion.variants.as_slice() {
        [] => true,
        [only] => *only == MotionVariant::from_legacy(&theme.animation),
        _ => false,
    }
}

/// Foco, seleção, loop e pílula do tema no tempo `scale` e na `amplitude`.
fn ambient_of(theme: &Theme, scale: f32, amplitude: f32, ambient_on: bool) -> Ambient {
    match resolved(theme) {
        Some(m) => Ambient::new(&m, valid_scale(scale), valid_scale(amplitude), ambient_on),
        None => Ambient::still(toolbox_core::theme::BarsStyle::Bars),
    }
}

/// Linha do tempo do tema na escala do tempo `scale` (0: sem animação; 1: a do tema) e na
/// `amplitude` (1: os quadros do tema; 0: parado no lugar).
fn timeline(theme: &Theme, scale: f32, amplitude: f32) -> Timeline {
    let k = valid_scale(scale);
    let amplitude = valid_scale(amplitude);
    let a = &theme.animation;
    let resolved = resolved(theme);
    let (open, close, open_ms, stagger, close_ms, close_stagger) = match resolved {
        Some(m) => (
            m.open,
            m.close,
            m.open_ms,
            m.stagger_ms,
            m.close_ms,
            m.close_stagger_ms,
        ),
        None => (
            OpenMotion::Pop,
            CloseMotion::Shrink,
            a.duration_ms,
            a.stagger_ms,
            a.duration_ms,
            None,
        ),
    };
    let (open_spec, close_spec) = (motion::open_spec(open), motion::close_spec(close));
    // As tabelas são constantes e todas são lidas (teste em `motion`); sem elas, parado.
    let (open_phase, close_phase) =
        motion::phases(&open_spec, &close_spec).unwrap_or_else(|| (Phase::still(), Phase::still()));
    Timeline {
        open: open_phase.amplified(amplitude),
        close: close_phase.amplified(amplitude),
        open_ms: open_ms as f32 * k,
        stagger_ms: stagger as f32 * k,
        close_ms: close_ms as f32 * k,
        close_stagger_ms: close_stagger.map(|ms| ms as f32 * k),
        dist: open_spec.dist,
    }
}

/// Transformação de um alvo: `xf` em volta de `origin`, com `--dx`/`--dy` = `d` e as medidas
/// do canvas multiplicadas por `unit`.
fn target_transform(xf: &Xf, origin: (f32, f32), d: (f32, f32), unit: f32) -> Transform {
    if *xf == Xf::IDENTITY {
        return Transform::identity();
    }
    let tx = xf.tx * unit + xf.kx * d.0;
    let ty = xf.ty * unit + xf.ky * d.1;
    Transform::from_translate(origin.0 + tx, origin.1 + ty)
        .pre_rotate(xf.rot)
        .pre_scale(xf.sx, xf.sy)
        .pre_translate(-origin.0, -origin.1)
}

/// Menor fator de escala dos dois eixos de `t` (texto não escala: some quando o alvo
/// encolhe numa direção, como o CRT que vira uma linha).
fn min_axis(t: &Transform) -> f32 {
    let a = t.sx.hypot(t.ky);
    let b = t.kx.hypot(t.sy);
    a.min(b)
}

/// Transformação que achata o alvo a ponto de não sobrar nada para desenhar.
fn degenerate(t: &Transform) -> bool {
    let det = t.sx * t.sy - t.kx * t.ky;
    !det.is_finite() || det.abs() < 1e-6
}

/// Tinta sólida com a opacidade do token vezes `alpha`.
/// `c` misturado com branco na fração `k` (0..=1), com a mesma opacidade.
fn lighten(c: Rgba, k: f32) -> Rgba {
    let up = |v: u8| (f32::from(v) + (255.0 - f32::from(v)) * k.clamp(0.0, 1.0)).round() as u8;
    Rgba::new(up(c.r), up(c.g), up(c.b), c.a)
}

/// Mistura `a` com `b` na fração `t` (0 = `a`), opaca.
pub(crate) fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let l = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgba::new(l(a.r, b.r), l(a.g, b.g), l(a.b, b.b), 255)
}

pub(crate) fn paint(c: Rgba, alpha: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(
        c.r,
        c.g,
        c.b,
        (f32::from(c.a) * alpha.clamp(0.0, 1.0)).round() as u8,
    );
    p.anti_alias = true;
    p
}

pub(crate) fn fill(pix: &mut PixmapMut, path: &Path, c: Rgba, alpha: f32, transform: Transform) {
    if c.is_transparent() || alpha <= 0.0 {
        return;
    }
    pix.fill_path(path, &paint(c, alpha), FillRule::Winding, transform, None);
}

fn stroke(
    pix: &mut PixmapMut,
    path: &Path,
    c: Rgba,
    alpha: f32,
    width: f32,
    dash: &[f32],
    transform: Transform,
) {
    if c.is_transparent() || alpha <= 0.0 || width <= 0.0 {
        return;
    }
    let stroke = Stroke {
        width,
        line_join: LineJoin::Miter,
        dash: (!dash.is_empty())
            .then(|| StrokeDash::new(dash.to_vec(), 0.0))
            .flatten(),
        ..Stroke::default()
    };
    pix.stroke_path(path, &paint(c, alpha), &stroke, transform, None);
}

/// Opacidade do token para o texto (que recebe a cor sem alfa).
fn text_alpha(c: Rgba, alpha: f32) -> f32 {
    f32::from(c.a) / 255.0 * alpha
}

/// Retângulo com cantos elípticos `(rx, ry)` em sentido horário a partir do canto superior
/// esquerdo (o `border-radius` do CSS).
pub(crate) fn corner_rect(x: f32, y: f32, w: f32, h: f32, radii: [(f32, f32); 4]) -> Option<Path> {
    const K: f32 = 0.552_284_8;
    let clamp = |(rx, ry): (f32, f32)| (rx.clamp(0.0, w / 2.0), ry.clamp(0.0, h / 2.0));
    let [(tlx, tly), (trx, tr_y), (brx, bry), (blx, bly)] = radii.map(clamp);
    let (r, b) = (x + w, y + h);
    let mut pb = PathBuilder::new();
    pb.move_to(x + tlx, y);
    pb.line_to(r - trx, y);
    pb.cubic_to(r - trx + trx * K, y, r, y + tr_y - tr_y * K, r, y + tr_y);
    pb.line_to(r, b - bry);
    pb.cubic_to(r, b - bry + bry * K, r - brx + brx * K, b, r - brx, b);
    pb.line_to(x + blx, b);
    pb.cubic_to(x + blx - blx * K, b, x, b - bly + bly * K, x, b - bly);
    pb.line_to(x, y + tly);
    pb.cubic_to(x, y + tly - tly * K, x + tlx - tlx * K, y, x + tlx, y);
    pb.close();
    pb.finish()
}

pub(crate) fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    corner_rect(x, y, w, h, [(r, r); 4])
}

pub(crate) fn polygon(points: &[(f32, f32)]) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    pb.finish()
}

/// Forma orgânica do Jellykit: cantos elípticos em porcentagens, alternando por `variant`.
fn blob(x: f32, y: f32, w: f32, h: f32, variant: usize) -> Option<Path> {
    // `border-radius` do canvas: horizontais / verticais, em % do lado.
    const SHAPES: [[(f32, f32); 4]; 3] = [
        [(0.48, 0.55), (0.52, 0.45), (0.45, 0.55), (0.55, 0.45)],
        [(0.55, 0.45), (0.45, 0.55), (0.52, 0.48), (0.48, 0.52)],
        [(0.46, 0.52), (0.54, 0.48), (0.50, 0.52), (0.50, 0.48)],
    ];
    let radii = SHAPES[variant % SHAPES.len()].map(|(rx, ry)| (rx * w, ry * h));
    corner_rect(x, y, w, h, radii)
}

/// Contorno de uma forma de item com caixa `(x, y, w, h)`. `radius` é o raio dos cantos
/// (`rounded`, `brick`) ou o corte (`cut_corners`); `step` é o degrau do `pixel`.
pub(crate) fn shape_path(
    shape: ItemShape,
    (x, y, w, h): (f32, f32, f32, f32),
    radius: f32,
    step: f32,
    variant: usize,
) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (r, b) = (x + w, y + h);
    match shape {
        ItemShape::Circle => corner_rect(x, y, w, h, [(w / 2.0, h / 2.0); 4]),
        ItemShape::Rounded | ItemShape::Brick => rounded_rect(x, y, w, h, radius),
        ItemShape::Square => Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect),
        ItemShape::Diamond => polygon(&[
            (x + w / 2.0, y),
            (r, y + h / 2.0),
            (x + w / 2.0, b),
            (x, y + h / 2.0),
        ]),
        ItemShape::Blob => blob(x, y, w, h, variant),
        ItemShape::CutCorners => {
            let c = radius.clamp(0.0, w.min(h) / 2.0);
            polygon(&[
                (x + c, y),
                (r, y),
                (r, b - c),
                (r - c, b),
                (x, b),
                (x, y + c),
            ])
        }
        ItemShape::Pixel => {
            let s = step.clamp(0.0, w.min(h) / 3.0);
            polygon(&[
                (x + s, y),
                (r - s, y),
                (r - s, y + s),
                (r, y + s),
                (r, b - s),
                (r - s, b - s),
                (r - s, b),
                (x + s, b),
                (x + s, b - s),
                (x, b - s),
                (x, y + s),
                (x + s, y + s),
            ])
        }
        ItemShape::Arch => corner_rect(
            x,
            y,
            w,
            h,
            [
                (w / 2.0, h / 2.0),
                (w / 2.0, h / 2.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
        ),
        ItemShape::ArchRight => corner_rect(
            x,
            y,
            w,
            h,
            [
                (0.0, 0.0),
                (w / 2.0, h / 2.0),
                (w / 2.0, h / 2.0),
                (0.0, 0.0),
            ],
        ),
        ItemShape::None => None,
    }
}

/// Faixa de relevo na base de uma forma retangular (`inset 0 -band 0` do CSS).
fn shade_band(
    shape: ItemShape,
    (x, y, w, h): (f32, f32, f32, f32),
    radius: f32,
    band: f32,
) -> Option<Path> {
    let band = band.min(h);
    match shape {
        ItemShape::Rounded | ItemShape::Brick => {
            let r = radius.min(band);
            corner_rect(
                x,
                y + h - band,
                w,
                band,
                [(0.0, 0.0), (0.0, 0.0), (r, r), (r, r)],
            )
        }
        ItemShape::Square | ItemShape::Pixel => {
            Rect::from_xywh(x, y + h - band, w, band).map(PathBuilder::from_rect)
        }
        _ => None,
    }
}

/// Coroa entre `r1` e `r2` no setor de `a0` a `a1` (radianos, sentido horário a partir do eixo x).
pub(crate) fn wedge(cx: f32, cy: f32, r1: f32, r2: f32, a0: f32, a1: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let steps = 24;
    for j in 0..=steps {
        let a = a0 + (a1 - a0) * j as f32 / steps as f32;
        let (x, y) = (cx + r2 * a.cos(), cy + r2 * a.sin());
        if j == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    for j in (0..=steps).rev() {
        let a = a0 + (a1 - a0) * j as f32 / steps as f32;
        pb.line_to(cx + r1 * a.cos(), cy + r1 * a.sin());
    }
    pb.close();
    pb.finish()
}

/// Arco aberto de raio `r`, de `a0` a `a1` (radianos).
pub(crate) fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let steps = 24;
    for j in 0..=steps {
        let a = a0 + (a1 - a0) * j as f32 / steps as f32;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if j == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.finish()
}

/// Arco de circunferência com centro `(cx, cy)` e raio `r`, começando em `start` voltas (zero
/// no topo) e cobrindo `sweep` voltas no sentido horário.
fn arc_path(cx: f32, cy: f32, r: f32, start: f32, sweep: f32) -> Option<Path> {
    let steps = ((sweep * 48.0).ceil() as usize).max(2);
    let mut path = PathBuilder::new();
    for j in 0..=steps {
        let a = (start + sweep * j as f32 / steps as f32) * TAU - FRAC_PI_2;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if j == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
    path.finish()
}

/// Maior diferença por canal entre pixels de um ícone ainda tratado como de uma cor só
/// (folga para o arredondamento do alfa pré-multiplicado).
const MONOCHROME_SPREAD: u32 = 40;

/// Ícone de uma cor só (simbólico ou de ação): a forma está toda no alfa e pode ser tingida.
/// Ícone de app tem várias cores; tingido, viraria um bloco liso na cor do tema.
fn monochrome(icon: &RadialIcon) -> bool {
    let (mut low, mut high) = ([u32::MAX; 3], [0_u32; 3]);
    // Só os pixels bem opacos: nas bordas suaves, desfazer a pré-multiplicação é impreciso.
    for p in icon
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] >= 128)
    {
        for c in 0..3 {
            let v = u32::from(p[c]) * 255 / u32::from(p[3]);
            low[c] = low[c].min(v);
            high[c] = high[c].max(v);
        }
    }
    (0..3).all(|c| high[c].saturating_sub(low[c]) <= MONOCHROME_SPREAD)
}

/// Cópia do ícone pré-multiplicado com todos os pixels na cor `c` (a forma vem do alfa).
fn tinted(icon: &RadialIcon, c: Rgba) -> Option<RadialIcon> {
    let rgba = icon
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = u32::from(p[3]) * u32::from(c.a) / 255;
            let mul = |v: u8| (u32::from(v) * a / 255) as u8;
            [mul(c.r), mul(c.g), mul(c.b), a as u8]
        })
        .collect();
    RadialIcon::new(icon.width(), icon.height(), rgba)
}

/// Escala válida para desenhar a pílula.
fn pill_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.25, 8.0)
    } else {
        1.0
    }
}

/// Linha de ajuda do seletor de miniaturas: página (ou como cancelar) e `close`, a dica de
/// como fechar a janela ([`toolbox_core::window_switcher::close_hint`]).
pub fn thumbnail_hint(page: (usize, usize), close: &str) -> String {
    if page.1 > 1 {
        format!(
            "{} / {}  ·  Roda muda a página  ·  {close}",
            page.0 + 1,
            page.1
        )
    } else {
        format!("Solte no centro para cancelar  ·  {close}")
    }
}

/// Fase periódica válida (só a parte fracionária conta).
fn phase_fract(phase: f32) -> f32 {
    if phase.is_finite() {
        phase.fract()
    } else {
        0.0
    }
}

impl Skin {
    /// P2: véu no monitor, cartões adaptáveis ao redor do centro e cartão em foco por cima,
    /// com a dica de fechar do `X` do controle.
    pub fn render_window_thumbnails(
        &self,
        pix: &mut PixmapMut<'_>,
        layout: crate::thumbnail_layout::ThumbnailLayout,
        scale: f32,
        cards: &[ThumbnailCard<'_>],
        selected: Option<usize>,
        page: (usize, usize),
    ) {
        let close = toolbox_core::window_switcher::close_hint(Some(0x133));
        self.render_window_thumbnails_with_hint(pix, layout, scale, cards, selected, page, &close);
    }

    /// Como [`Skin::render_window_thumbnails`], com `close` na linha de ajuda (a dica do botão
    /// que realmente fecha a janela no controle).
    #[allow(clippy::too_many_arguments)] // Motivo: o quadro inteiro numa chamada, como as outras `render_*`.
    pub fn render_window_thumbnails_with_hint(
        &self,
        pix: &mut PixmapMut<'_>,
        layout: crate::thumbnail_layout::ThumbnailLayout,
        scale: f32,
        cards: &[ThumbnailCard<'_>],
        selected: Option<usize>,
        page: (usize, usize),
        close: &str,
    ) {
        let w = &self.theme.window;
        let veil = w.background;
        pix.fill(Color::from_rgba8(veil.r, veil.g, veil.b, 222));
        let ui_unit = layout.unit().clamp(0.7, 1.35) * scale;
        let (cx, cy) = layout.midpoint();
        let (cx, cy) = (cx * scale, cy * scale);
        let hint = thumbnail_hint(page, close);
        if let Some(circle) = PathBuilder::from_circle(cx, cy, 13.0 * ui_unit) {
            pix.stroke_path(
                &circle,
                &paint(w.dim, 0.8),
                &Stroke {
                    width: 1.5 * ui_unit,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
        let hint_size = 13.0 * ui_unit;
        let hint_width = self.window_text_width(&hint, hint_size);
        let max_hint_w = (pix.width() as f32 - 32.0 * scale).max(60.0);
        self.window_text(
            pix,
            &hint,
            cx - hint_width.min(max_hint_w) / 2.0,
            layout.hint_baseline_y() * scale,
            hint_size,
            w.dim.rgb(),
            1.0,
            max_hint_w,
        );

        for index in (0..cards.len())
            .filter(|&i| Some(i) != selected)
            .chain(selected)
        {
            let Some(card) = cards.get(index) else {
                continue;
            };
            let focused = selected == Some(index);
            let rect = layout.card(index, focused);
            let Some(rect) = Rect::from_xywh(
                rect.left() * scale,
                rect.top() * scale,
                rect.width() * scale,
                rect.height() * scale,
            ) else {
                continue;
            };
            self.render_thumbnail_card(pix, rect, layout, scale, card, focused);
        }
    }

    fn render_thumbnail_card(
        &self,
        pix: &mut PixmapMut<'_>,
        rect: Rect,
        layout: crate::thumbnail_layout::ThumbnailLayout,
        scale: f32,
        card: &ThumbnailCard<'_>,
        focused: bool,
    ) {
        let x = rect.left();
        let y = rect.top();
        let w = rect.width();
        let h = rect.height();
        let tokens = &self.theme.window;
        let radius =
            (tokens.radius.min(24.0) * (layout.card_size().1 / 240.0).clamp(0.65, 1.25)) * scale;
        let Some(panel) = rounded_rect(x, y, w, h, radius) else {
            return;
        };
        // Sombra dura do tema (Memphis, Pixel, Bauhaus…), atrás do cartão.
        if tokens.shadow.is_visible() {
            let shadow = tokens.shadow.color.get(0).copied().unwrap_or(tokens.border);
            if let Some(back) = rounded_rect(
                x + tokens.shadow.x * scale,
                y + tokens.shadow.y * scale,
                w,
                h,
                radius,
            ) {
                pix.fill_path(
                    &back,
                    &paint(shadow, 1.0),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        let color = if focused {
            mix(tokens.field, tokens.highlight, 0.22)
        } else {
            tokens.field
        };
        pix.fill_path(
            &panel,
            &paint(color, 1.0),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        let inset = layout.card_inset() * scale;
        let footer = layout.card_footer_height(focused) * scale;
        let image_height = (h - footer - inset).max(1.0);
        let image_width = (w - 2.0 * inset).max(1.0);
        let art = card.image.or_else(|| {
            let icon = card.icon?;
            tiny_skia::PixmapRef::from_bytes(icon.rgba(), icon.width(), icon.height())
        });
        if let Some(art) = art {
            let max_height = if card.image.is_some() {
                image_height
            } else {
                (image_height * 0.56).min(140.0 * scale)
            };
            let max_width = if card.image.is_some() {
                image_width
            } else {
                (image_width * 0.42).min(140.0 * scale)
            };
            let ratio = (max_width / art.width() as f32).min(max_height / art.height() as f32);
            let tx = x + (w - art.width() as f32 * ratio) / 2.0;
            let ty = y + inset + (image_height - art.height() as f32 * ratio) / 2.0;
            let quality = if card.image.is_some() {
                tiny_skia::FilterQuality::Bilinear
            } else {
                tiny_skia::FilterQuality::Nearest
            };
            pix.draw_pixmap(
                0,
                0,
                art,
                &tiny_skia::PixmapPaint {
                    quality,
                    ..Default::default()
                },
                Transform::from_row(ratio, 0.0, 0.0, ratio, tx.round(), ty.round()),
                None,
            );
        } else {
            // Ícone de janela enquanto o ícone do aplicativo está sendo carregado.
            let icon_h = (image_height * 0.24).clamp(24.0 * scale, 64.0 * scale);
            let icon_w = icon_h * 1.45;
            let outline = rounded_rect(
                x + (w - icon_w) / 2.0,
                y + inset + (image_height - icon_h) / 2.0,
                icon_w,
                icon_h,
                (icon_h * 0.12).max(2.0),
            );
            if let Some(outline) = outline {
                pix.stroke_path(
                    &outline,
                    &paint(tokens.dim, 1.0),
                    &Stroke {
                        width: (2.0 * scale).max(1.0),
                        ..Stroke::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
        let label = if focused && !card.app.is_empty() && card.app != card.title {
            format!("{} · {}", card.app, card.title)
        } else {
            card.title.to_owned()
        };
        let title_size = layout.card_title_size(focused) * scale;
        let baseline_pad = (footer - title_size).max(4.0 * scale) * 0.45;
        self.window_text(
            pix,
            &label,
            x + inset,
            y + h - baseline_pad,
            title_size,
            tokens.text.rgb(),
            1.0,
            image_width,
        );
        let edge = if focused {
            tokens.highlight
        } else {
            tokens.border
        };
        let edge_width = tokens.border_width.max(1.0) + if focused { 1.0 } else { 0.0 };
        pix.stroke_path(
            &panel,
            &paint(edge, 1.0),
            &Stroke {
                width: edge_width * scale,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }

    /// Monta o desenho do tema, carregando as fontes que ele cita.
    pub fn new(theme: Theme) -> Self {
        let weight = theme.font.weight;
        let base = face_for(&theme.font.family, weight).or_else(default_face);
        let own = |family: &Option<String>| {
            family
                .as_deref()
                .and_then(|f| face_for(f, weight))
                .or_else(|| base.clone())
        };
        Self {
            label: own(&theme.label.font),
            pill: own(&theme.pill.font),
            badge: own(&theme.item.badge.font),
            base,
            timeline: timeline(&theme, 1.0, 1.0),
            ambient: ambient_of(&theme, 1.0, 1.0, true),
            time_scale: 1.0,
            amplitude: 1.0,
            ambient_on: true,
            legacy_classic: theme.ring.style == RingStyle::Slices && legacy_motion(&theme),
            backdrop_mode: theme.backdrop.mode.unwrap_or_default(),
            backdrop_letter: theme
                .backdrop
                .letter(theme.backdrop.mode.unwrap_or_default()),
            theme,
            highlights: Vec::new(),
            item_badges: Vec::new(),
            item_sources: Vec::new(),
            item_looks: Vec::new(),
            backdrop_apart: false,
            pulse: None,
            scratch: RefCell::default(),
        }
    }

    /// Tempo e amplitude do movimento.
    ///
    /// `time_scale` ([`toolbox_core::Config::time_scale`], já multiplicada pelo "Reduzir
    /// movimento" do KDE) multiplica a duração e o atraso entre itens da abertura e do
    /// fechamento, as durações da seleção e da entrada da pílula, o período do foco e do loop,
    /// a fusão entre temas e o ciclo de foco dos ícones. 0: sem animação (o primeiro quadro já
    /// é o final, o fechamento é instantâneo e foco e loop ficam parados).
    ///
    /// `amplitude` ([`toolbox_core::Config::motion_amplitude`]) leva cada quadro-chave da
    /// abertura, do fechamento, do foco, da seleção e da pílula ao neutro (translação e giro
    /// para 0, escala para 1), sem mexer na opacidade, nos filtros nem no tempo. 1: os
    /// quadros do tema.
    ///
    /// Valor inválido (negativo, NaN ou infinito) vale 1.
    pub fn set_motion(&mut self, time_scale: f32, amplitude: f32) {
        self.time_scale = valid_scale(time_scale);
        self.amplitude = valid_scale(amplitude);
        self.rebuild_motion();
    }

    /// Liga ou desliga o loop com o menu aberto
    /// ([`toolbox_core::Config::motion_loop_for`]). Desligado, o menu parado não pede quadro
    /// algum por causa do loop.
    pub fn set_motion_loop(&mut self, on: bool) {
        self.ambient_on = on;
        self.ambient = ambient_of(&self.theme, self.time_scale, self.amplitude, on);
    }

    fn rebuild_motion(&mut self) {
        self.timeline = timeline(&self.theme, self.time_scale, self.amplitude);
        self.ambient = ambient_of(
            &self.theme,
            self.time_scale,
            self.amplitude,
            self.ambient_on,
        );
    }

    /// Escala do tempo em vigor ([`Skin::set_motion`]).
    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }

    /// Amplitude do movimento em vigor ([`Skin::set_motion`]).
    pub fn amplitude(&self) -> f32 {
        self.amplitude
    }

    /// Loop com o menu aberto ligado ([`Skin::set_motion_loop`]).
    pub fn motion_loop(&self) -> bool {
        self.ambient_on
    }

    /// Duração da fusão ao entrar neste tema vindo de outro, em ms
    /// ([`crate::FUSION_MS`] na escala do tempo em vigor). 0: troca seca.
    pub fn fusion_ms(&self) -> f32 {
        crate::FUSION_MS * self.time_scale
    }

    /// Duração do piscar de confirmação de um item que mantém o menu aberto (ex.: volume),
    /// em ms. 0 quando as animações estão desligadas (`time_scale == 0`).
    pub fn pulse_ms(&self) -> f32 {
        if self.time_scale <= 0.0 {
            return 0.0;
        }
        self.ambient.select_total().max(180.0 * self.time_scale)
    }

    /// Item a piscar para confirmar uma ação sem fechar o menu (`Some((índice, ms))`), ou
    /// `None` sem pulso ativo. Vale até a próxima chamada.
    pub fn set_pulse(&mut self, pulse: Option<(usize, f32)>) {
        self.pulse = pulse;
    }

    /// Destaque próprio de cada item do nível a desenhar (cor e forma de
    /// [`toolbox_core::menu::MenuItem::effective_highlight`]), alinhado aos rótulos. Vale até a
    /// próxima chamada; vazio, todos seguem o tema. A cor pinta o item no lugar da cor do tema,
    /// em foco ou não (o foco continua com o resto do tratamento do tema: escala, halo, borda),
    /// e a forma troca a do tema. Um item com cor e sem forma no tema ganha a forma arredondada.
    pub fn set_highlights(&mut self, highlights: &[Highlight]) {
        if self.highlights != highlights {
            self.highlights = highlights.to_vec();
            // As camadas do menu parado guardam os itens já pintados.
            self.scratch.get_mut().still = None;
        }
    }

    /// Selo próprio no canto de cada item (ex.: número de janelas de um app no seletor radial),
    /// alinhado aos rótulos. Aparece em qualquer tema mesmo quando `item.badge.show == false`.
    pub fn set_item_badges(&mut self, badges: &[Option<String>]) {
        if self.item_badges != badges {
            self.item_badges = badges.to_vec();
            self.scratch.get_mut().still = None;
        }
    }

    /// Tema próprio de cada item do nível a desenhar, alinhado aos rótulos (`None`: segue o
    /// tema do nível). O item com tema próprio é desenhado com a pílula, o foco, os ícones e
    /// o rótulo do tema dele; o anel, o fundo, o centro e o movimento continuam os do nível.
    /// No estilo de fatias, ele sai como a pílula do tema dele no lugar da fatia. Vale até a
    /// próxima chamada; vazio (ou só `None`), o menu sai igual ao de antes.
    pub fn set_item_looks(&mut self, looks: &[Option<Arc<ItemLook>>]) {
        let last = looks.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        let looks = &looks[..last];
        let same = self.item_sources.len() == looks.len()
            && self
                .item_sources
                .iter()
                .zip(looks)
                .all(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.theme == b.theme,
                    (None, None) => true,
                    _ => false,
                });
        if same {
            return;
        }
        self.item_sources = looks.to_vec();
        self.item_looks = looks
            .iter()
            .map(|look| look.as_ref().map(|look| look.over(&self.theme)))
            .collect();
        // As camadas do menu parado guardam os itens já pintados.
        self.scratch.get_mut().still = None;
    }

    /// Tema do item `index`: o próprio ([`Skin::set_item_looks`]) ou o do nível.
    fn item_theme(&self, index: usize) -> &Theme {
        self.item_look(index)
            .map_or(&self.theme, |look| &look.theme)
    }

    fn item_look(&self, index: usize) -> Option<&ItemLook> {
        self.item_looks.get(index).and_then(Option::as_ref)
    }

    /// Com `true`, [`Skin::render_menu_frame`] desenha tudo menos o fundo do tema (o disco ou
    /// o quadrado de `backdrop`), que a fusão entre temas desenha à parte com
    /// [`Skin::render_backdrop`]: o fundo se mistura sem escala, e as formas por cima. Vale até a
    /// próxima chamada.
    pub fn set_backdrop_apart(&mut self, apart: bool) {
        if self.backdrop_apart != apart {
            self.backdrop_apart = apart;
            // O corpo guardado do menu parado leva as sombras das pílulas só sem o fundo à
            // parte ([`Skin::shadows_on_items`]).
            if let Some(layers) = self.scratch.get_mut().still.as_mut() {
                layers.key = None;
            }
        }
    }

    /// Modo e versão do fundo do menu (`Config::backdrop_mode` e `Backdrop::letter` do
    /// núcleo). Sem chamada, vale o que o tema diz (`[backdrop] mode` e a letra do modo; sem
    /// as chaves, o disco A). Refaz o fundo guardado do menu parado.
    pub fn set_backdrop(&mut self, mode: BackdropMode, letter: VariantLetter) {
        if (self.backdrop_mode, self.backdrop_letter) != (mode, letter) {
            self.backdrop_mode = mode;
            self.backdrop_letter = letter;
            self.scratch.get_mut().still = None;
        }
    }

    /// Modo e versão do fundo em vigor ([`Skin::set_backdrop`]).
    pub fn backdrop(&self) -> (BackdropMode, VariantLetter) {
        (self.backdrop_mode, self.backdrop_letter)
    }

    /// Só o fundo do tema, parado, em `pixmap` (limpo antes), no lugar em que
    /// [`Skin::render_menu_frame`] o põe, no modo e na versão em vigor. `false`: nada
    /// desenhado (tema sem fundo no disco e no anel, menu vazio), ou o visual original, que
    /// não usa fundo.
    pub fn render_backdrop(&self, pixmap: &mut PixmapMut, layout: &RadialLayout) -> bool {
        pixmap.fill(Color::TRANSPARENT);
        if self.legacy_classic || layout.n_items == 0 {
            return false;
        }
        // Aqui as sombras das pílulas vão no fundo, em repouso: o corpo sai sem elas.
        self.draw_backdrop_all(pixmap, layout, 1.0, 1.0, Transform::identity())
    }

    /// Destaque do item `index` (padrão: segue o tema).
    fn highlight(&self, index: usize) -> Highlight {
        self.highlights.get(index).copied().unwrap_or_default()
    }

    /// O tema padrão, o visual original do ToolBox.
    pub fn toolbox() -> Self {
        Self::new(Theme::toolbox())
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Visual original: fatias na coroa, com ícone e rótulo empilhados.
    fn classic(&self) -> bool {
        self.theme.ring.style == RingStyle::Slices
    }

    /// Lado em pixels físicos em que os ícones devem chegar ao desenho do menu.
    pub fn icon_px(&self, layout: &RadialLayout) -> u32 {
        (self.theme.item.icon_size * layout.scale).round().max(1.0) as u32
    }

    /// Tempo total da abertura de um menu com `n_items`, em ms: depois disso o desenho fica
    /// parado e quem integra não precisa pedir mais quadros.
    pub fn open_animation_ms(&self, n_items: usize) -> f32 {
        if self.legacy_classic {
            return self.timeline.open_ms;
        }
        self.timeline.open_total(n_items)
    }

    /// Tempo total do fechamento de um menu com `n_items`, em ms: depois disso nada aparece
    /// e a surface pode sumir. 0: fecha na hora.
    pub fn close_animation_ms(&self, n_items: usize) -> f32 {
        if self.legacy_classic {
            return self.timeline.close_ms;
        }
        self.timeline.close_total(n_items)
    }

    /// Tempo total do fechamento quando o item em foco foi escolhido (`chosen`): o maior entre
    /// o fechamento e a seleção (com a onda). Com o fechamento instantâneo, 0.
    pub fn closing_ms(&self, n_items: usize, chosen: bool) -> f32 {
        let close = self.close_animation_ms(n_items);
        if !chosen || close <= 0.0 {
            return close;
        }
        close.max(self.ambient.select_total())
    }

    /// O quadro `frame` ainda muda com o tempo: quem integra pede o próximo frame callback só
    /// nesse caso. Aberto: durante a abertura, com o loop ligado, com um item em foco que
    /// anima ou durante o ciclo de `focus_icon`, o ícone do item em foco, que acabou de ganhar
    /// o foco ([`Skin::focus_icon_ms`]); fechando: até o fim de [`Skin::closing_ms`].
    /// Intensidade 0 e loop desligado (ou sem item em foco) não pedem quadro algum depois do
    /// primeiro; ícone sem ciclo (do sistema, ou glyph vetorial sem ciclo) também não.
    pub fn menu_animating(
        &self,
        n_items: usize,
        hovered: Option<usize>,
        focus_icon: Option<&RadialIcon>,
        frame: &MenuFrame,
    ) -> bool {
        if n_items == 0 {
            return false;
        }
        match frame.closing_ms {
            Some(ms) => ms < self.closing_ms(n_items, frame.chosen),
            None => {
                let focus = hovered.is_some_and(|h| h < n_items);
                let pulsing = self
                    .pulse
                    .is_some_and(|(idx, ms)| idx < n_items && ms < self.pulse_ms());
                frame.since_open_ms < self.open_animation_ms(n_items)
                    || self.ambient.ambient.is_some()
                    || (focus && self.ambient.focus.is_some())
                    || (focus && frame.since_focus_ms < self.focus_icon_ms(focus_icon))
                    || pulsing
            }
        }
    }

    /// Duração do ciclo de `icon` ao ganhar o foco, em ms, na escala do tempo em vigor: depois
    /// disso o ícone em foco volta ao glyph parado do cache. 0 quando nada anima: sem ícone,
    /// ícone do sistema (sem origem de glyph), glyph vetorial sem ciclo, ícone que o tema não
    /// desenha (rótulo dentro do item) ou tempo 0. Glyph em pixel: [`glyphs::FOCUS_CYCLE_MS`];
    /// vetorial: o ciclo dele ([`glyphs::focus_cycle_ms`]).
    pub fn focus_icon_ms(&self, icon: Option<&RadialIcon>) -> f32 {
        let drawn = self.classic() || self.theme.label.position != LabelPosition::Inside;
        // O desenho usa a variante de foco quando existe: é a origem dela que conta.
        let src = icon
            .filter(|_| drawn)
            .map(|i| i.focused_glyph.as_deref().unwrap_or(i))
            .and_then(RadialIcon::source);
        src.map_or(0.0, |s| {
            glyphs::focus_cycle_ms(s.name, s.style.grid.is_some(), self.time_scale)
        })
    }

    /// Desenha o menu no instante `frame`, com o foco cíclico no item `hovered`, o loop com o
    /// menu aberto e, no fechamento depois de uma escolha, a seleção (e a onda). Os outros
    /// argumentos como em [`Skin::render_menu`].
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    pub fn render_menu_frame(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        frame: MenuFrame,
    ) {
        let progress = match frame.closing_ms {
            Some(ms) => Progress::Closing(ms),
            None => Progress::Millis(frame.since_open_ms),
        };
        self.render_menu_live(
            pixmap,
            layout,
            labels,
            icons,
            hovered,
            back,
            progress,
            Some(frame),
        );
    }

    /// Duração da entrada da pílula, em ms (0: entra parada).
    pub fn pill_entry_ms(&self) -> f32 {
        if self.ambient.pill.is_some() {
            self.ambient.pill_ms
        } else {
            0.0
        }
    }

    /// Aplica a entrada da pílula (`PILLIN` da versão) ao quadro já desenhado em `pix`,
    /// `elapsed_ms` depois de ela aparecer: move, escala, esmaece ou recorta o quadro inteiro.
    /// Depois de [`Skin::pill_entry_ms`] não faz nada. As medidas do canvas valem em px
    /// lógicos, vezes `scale`.
    pub fn pill_entry(&self, pix: &mut PixmapMut, elapsed_ms: f32, scale: f32) {
        let Some(look) = self.ambient.pill_look(elapsed_ms) else {
            return;
        };
        let scale = pill_scale(scale);
        let (w, h) = (pix.width(), pix.height());
        let center = (w as f32 / 2.0, h as f32 / 2.0);
        if look.xf != Xf::IDENTITY || look.opacity < 1.0 {
            let mut scratch = self.scratch.borrow_mut();
            let Some(copy) = reuse(&mut scratch.pill, w, h) else {
                return;
            };
            copy.data_mut().copy_from_slice(pix.data_mut());
            pix.fill(Color::TRANSPARENT);
            let t = target_transform(&look.xf, center, (0.0, 0.0), scale);
            if look.opacity > 0.0 && !degenerate(&t) {
                let paint = tiny_skia::PixmapPaint {
                    opacity: look.opacity,
                    quality: tiny_skia::FilterQuality::Bilinear,
                    ..tiny_skia::PixmapPaint::default()
                };
                pix.draw_pixmap(0, 0, copy.as_ref(), &paint, t, None);
            }
        }
        if let Some(clip) = look.clip {
            motion::clip(pix.data_mut(), w as usize, h as usize, clip, center);
        }
    }

    /// Desenha o menu `elapsed_ms` depois da abertura (0 ou menos: nada; depois de
    /// [`Skin::open_animation_ms`]: parado). `back` como em [`crate::render_menu`].
    #[allow(clippy::too_many_arguments)] // O quadro, o estado do menu e o instante são independentes.
    pub fn render_menu(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        elapsed_ms: f32,
    ) {
        self.render_menu_at(
            pixmap,
            layout,
            labels,
            icons,
            hovered,
            back,
            Progress::Millis(elapsed_ms),
        );
    }

    /// Desenha o fechamento do menu, `elapsed_ms` depois de ele começar: parte do menu parado
    /// e, depois de [`Skin::close_animation_ms`], não desenha nada. Os outros argumentos como
    /// em [`Skin::render_menu`] (o estado do menu no instante em que ele fechou).
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    pub fn render_menu_closing(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        elapsed_ms: f32,
    ) {
        self.render_menu_at(
            pixmap,
            layout,
            labels,
            icons,
            hovered,
            back,
            Progress::Closing(elapsed_ms),
        );
    }

    /// Como [`Skin::render_menu`], com o progresso em fração da abertura (a API antiga).
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    pub(crate) fn render_menu_fraction(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        t_anim: f32,
    ) {
        self.render_menu_at(
            pixmap,
            layout,
            labels,
            icons,
            hovered,
            back,
            Progress::Fraction(t_anim),
        );
    }

    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    fn render_menu_at(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        progress: Progress,
    ) {
        self.render_menu_live(pixmap, layout, labels, icons, hovered, back, progress, None);
    }

    /// Foco, seleção e loop do quadro `frame` (sem ele, nada disso anima: a API antiga).
    fn live(&self, frame: Option<MenuFrame>) -> Option<Live> {
        let f = frame?;
        Some(Live {
            focus_ms: f.since_focus_ms,
            loop_ms: f.closing_ms.is_none().then_some(f.since_open_ms),
            select_ms: f.closing_ms.filter(|_| f.chosen),
        })
    }

    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    fn render_menu_live(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        progress: Progress,
        frame: Option<MenuFrame>,
    ) {
        pixmap.fill(Color::TRANSPARENT);
        if layout.n_items == 0 {
            return;
        }
        let live = self.live(frame);
        if self.legacy_classic {
            // Fração da abertura; no fechamento, o caminho inverso.
            let part = |ms: f32, total: f32| {
                if total > 0.0 {
                    ms / total
                } else if ms > 0.0 {
                    1.0
                } else {
                    0.0
                }
            };
            let t = match progress {
                Progress::Fraction(t) => t,
                Progress::Millis(ms) => part(ms, self.timeline.open_ms),
                Progress::Closing(ms) => {
                    let ms = if ms.is_finite() {
                        ms.max(0.0)
                    } else {
                        f32::MAX
                    };
                    1.0 - part(ms, self.timeline.close_ms).min(1.0)
                }
            };
            self.classic_menu(pixmap, layout, labels, icons, hovered, back, t, live);
        } else {
            let moment = match progress {
                Progress::Fraction(t) => Moment::Open(t * self.open_animation_ms(layout.n_items)),
                Progress::Millis(ms) => Moment::Open(ms),
                Progress::Closing(ms) => Moment::Close(ms),
            };
            self.moved_menu(pixmap, layout, labels, icons, hovered, back, moment, live);
        }
    }

    // ----------------------------------------------------------------------- visual original

    /// Cor do setor ou do item em foco.
    fn focus_color(&self, index: usize) -> Rgba {
        if self.theme.ring.focus.is_transparent() {
            self.item_theme(index)
                .item_focus
                .fill
                .get(index)
                .copied()
                .unwrap_or(Rgba::TRANSPARENT)
        } else {
            self.theme.ring.focus
        }
    }

    /// Texto do rótulo do item `index` conforme o tema (`None`: sem rótulo).
    fn label_text(&self, index: usize, label: &str) -> Option<String> {
        let tokens = &self.item_theme(index).label;
        let text = match tokens.content {
            LabelContent::Name => label.to_owned(),
            LabelContent::Number => format!("{:02}", index + 1),
            LabelContent::NumberedName => format!("[{}] {label}", index + 1),
            LabelContent::None => return None,
        };
        Some(tokens.case.apply(&text))
    }

    /// Abertura original do estilo `slices` (fração `t_anim`), com o foco e a seleção da
    /// versão no item em foco.
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    fn classic_menu(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        t_anim: f32,
        live: Option<Live>,
    ) {
        let t = if t_anim.is_finite() {
            t_anim.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if t == 0.0 {
            return;
        }
        let ease = 1.0 - (1.0 - t).powi(3);
        let grow = 0.86 + 0.14 * ease;
        let mut scratch = self.scratch.borrow_mut();
        for i in 0..layout.n_items {
            let label = labels.get(i).copied().unwrap_or("");
            let icon = icons.get(i).copied().flatten();
            let focused = hovered == Some(i);
            let anchor = self.anchor(layout, i, grow);
            let ((focus_t, focus_a), focus_f) =
                self.focus_extra(focused, live, anchor, layout.scale);
            let ((pulse_t, pulse_a), pulse_f) = self.pulse_extra(i, anchor, layout.scale);
            let extra = (focus_t.pre_concat(pulse_t), focus_a * pulse_a);
            let filter = focus_f.then(pulse_f);
            let alpha = ease * extra.1;
            if alpha <= 0.0 || degenerate(&extra.0) {
                continue;
            }
            let icon_ms = live.filter(|_| focused).map(|l| l.focus_ms);
            let draw = |pix: &mut PixmapMut| {
                if self.item_look(i).is_some() {
                    self.draw_item(
                        pix, layout, i, label, icon, focused, alpha, extra.0, icon_ms,
                    );
                } else {
                    self.classic_slice(
                        pix, layout, i, label, icon, focused, grow, alpha, extra.0, icon_ms,
                    );
                }
            };
            let around = (!filter.is_none()).then(|| self.slice_box(layout, i, grow, extra.0));
            self.draw_filtered(
                pixmap,
                &mut scratch.filter,
                filter,
                around,
                layout.scale,
                draw,
            );
        }
        drop(scratch);
        if let Some(back_hovered) = back {
            self.classic_back(
                pixmap,
                layout,
                back_hovered,
                grow,
                ease,
                Transform::identity(),
            );
        }
    }

    /// Ponto de referência do item `i`: o centro do ícone e do rótulo nas fatias, o centro do
    /// item nos outros estilos.
    fn anchor(&self, layout: &RadialLayout, i: usize, grow: f32) -> (f32, f32) {
        let (cx, cy) = layout.center;
        let angle = i as f32 * TAU / layout.n_items.max(1) as f32 - FRAC_PI_2;
        let r = if self.classic() {
            117.0 * layout.scale * grow
        } else {
            ITEM_RADIUS * layout.scale
        };
        (cx + r * angle.cos(), cy + r * angle.sin())
    }

    /// Transformação, opacidade e filtro extras do item em foco: o ciclo do foco e, fechando
    /// depois da escolha, a seleção. Item fora de foco (ou sem `live`): nada.
    fn focus_extra(
        &self,
        focused: bool,
        live: Option<Live>,
        anchor: (f32, f32),
        scale: f32,
    ) -> ((Transform, f32), Filter) {
        let mut t = Transform::identity();
        let mut alpha = 1.0;
        let mut filter = Filter::NONE;
        let (true, Some(live)) = (focused, live) else {
            return ((t, alpha), filter);
        };
        let unit = ANIM_K * scale;
        let mut add = |look: Look| {
            t = t.pre_concat(target_transform(&look.xf, anchor, (0.0, 0.0), unit));
            alpha *= look.opacity;
            filter = filter.then(look.filter);
        };
        if let Some(focus) = &self.ambient.focus {
            add(focus.eval(live.focus_ms));
        }
        if let Some(look) = live.select_ms.and_then(|ms| self.ambient.select_look(ms)) {
            add(look);
        }
        ((t, alpha), filter)
    }

    /// Piscar de confirmação de um item que mantém o menu aberto (ex.: volume).
    fn pulse_extra(
        &self,
        index: usize,
        anchor: (f32, f32),
        scale: f32,
    ) -> ((Transform, f32), Filter) {
        let total = self.pulse_ms();
        let Some((idx, ms)) = self.pulse else {
            return ((Transform::identity(), 1.0), Filter::NONE);
        };
        if idx != index || !ms.is_finite() || ms < 0.0 || ms >= total || total <= 0.0 {
            return ((Transform::identity(), 1.0), Filter::NONE);
        }
        let unit = ANIM_K * scale;
        if let Some(look) = self.ambient.select_look(ms) {
            let t = target_transform(&look.xf, anchor, (0.0, 0.0), unit);
            return ((t, look.opacity), look.filter);
        }
        let phase = (std::f32::consts::PI * (ms / total).clamp(0.0, 1.0)).sin();
        let grow = 1.0 + 0.08 * phase * self.amplitude.clamp(0.0, 2.0);
        let t = Transform::from_translate(anchor.0, anchor.1)
            .pre_scale(grow, grow)
            .pre_translate(-anchor.0, -anchor.1);
        let filter = Filter {
            brightness: 1.0 + 0.35 * phase,
            ..Filter::NONE
        };
        ((t, 1.0), filter)
    }

    /// Desenha com `draw` direto em `pix`, ou, com filtro (brilho, inversão, desfoque,
    /// separação RGB, brilho em volta), numa camada à parte que é filtrada e composta.
    /// `around`: (centro na tela, meia largura, meia altura) da caixa a filtrar; sem ela, o
    /// quadro inteiro. `layer` é reaproveitada entre chamadas (e entre quadros): só a caixa é
    /// limpa, filtrada e composta, então o que `draw` deixar fora dela nunca é lido.
    fn draw_filtered(
        &self,
        pix: &mut PixmapMut,
        layer: &mut Option<tiny_skia::Pixmap>,
        filter: Filter,
        around: Option<((f32, f32), f32, f32)>,
        scale: f32,
        draw: impl Fn(&mut PixmapMut),
    ) {
        if filter.is_none() {
            draw(pix);
            return;
        }
        let (w, h) = (pix.width(), pix.height());
        let Some(layer) = reuse(layer, w, h) else {
            draw(pix);
            return;
        };
        let unit = ANIM_K * scale;
        let blur = (filter.blur * unit * 3f32.sqrt()).round().max(0.0) as usize;
        let glow = (filter.glow * unit * 3f32.sqrt()).round().max(0.0) as usize;
        let split = (filter.split * unit).round() as i32;
        let margin = 2.0 * blur.max(glow) as f32 + split.unsigned_abs() as f32;
        let region = match around {
            Some((c, hw, hh)) => Region::around(w, h, c, hw + margin, hh + margin),
            None => Some(Region::full(w, h)),
        };
        let Some(region) = region else {
            return;
        };
        let width = w as usize;
        // Sobras de um desenho anterior fora da caixa dele podem cair nesta caixa.
        motion::clear(layer.data_mut(), width, region);
        draw(&mut layer.as_mut());
        motion::color_matrix(
            layer.data_mut(),
            width,
            region,
            filter.hue,
            filter.brightness,
        );
        motion::invert(layer.data_mut(), width, region, filter.invert);
        motion::blur(layer.data_mut(), width, region, blur);
        if glow > 0 {
            let acc = self.theme.palette.accent;
            motion::glow(
                pix.data_mut(),
                layer.data(),
                width,
                region,
                [acc.r, acc.g, acc.b],
                glow,
            );
        }
        motion::composite(pix.data_mut(), layer.data(), width, region, split);
    }

    /// Uma fatia do visual original: setor, ícone e rótulo. `grow` e `alpha` são os da
    /// abertura original; `transform` move a fatia inteira (texto não gira nem escala: vai
    /// para onde o ponto de referência foi e some quando a fatia achata).
    #[allow(clippy::too_many_arguments)] // Item, estado, abertura e transformação.
    fn classic_slice(
        &self,
        pixmap: &mut PixmapMut,
        layout: &RadialLayout,
        i: usize,
        label: &str,
        icon: Option<&RadialIcon>,
        focused: bool,
        grow: f32,
        alpha: f32,
        transform: Transform,
        icon_ms: Option<f32>,
    ) {
        let (cx, cy) = layout.center;
        let step = TAU / layout.n_items as f32;
        let angle = i as f32 * step - FRAC_PI_2;
        let gap = 0.018;
        let mut path = PathBuilder::new();
        for j in 0..=40 {
            let a = angle - step / 2.0 + gap + j as f32 * (step - 2.0 * gap) / 40.0;
            let x = cx + layout.outer_radius * grow * a.cos();
            let y = cy + layout.outer_radius * grow * a.sin();
            if j == 0 {
                path.move_to(x, y);
            } else {
                path.line_to(x, y);
            }
        }
        for j in (0..=40).rev() {
            let a = angle - step / 2.0 + gap + j as f32 * (step - 2.0 * gap) / 40.0;
            path.line_to(
                cx + layout.inner_radius * grow * a.cos(),
                cy + layout.inner_radius * grow * a.sin(),
            );
        }
        path.close();
        let c = match (self.highlight(i).color, focused) {
            // Sem outra marca de foco na fatia, o destaque em foco clareia um quarto.
            (Some(own), true) => lighten(own, 0.25),
            (Some(own), false) => own,
            (None, true) => self.focus_color(i),
            (None, false) => self
                .theme
                .item
                .fill
                .get(i)
                .copied()
                .unwrap_or(Rgba::TRANSPARENT),
        };
        let mut paint = Paint::default();
        paint.set_color_rgba8(c.r, c.g, c.b, (f32::from(c.a) * alpha) as u8);
        let anchor_r = 117.0 * layout.scale * grow;
        let anchor_x = cx + anchor_r * angle.cos();
        let anchor_y = cy + anchor_r * angle.sin();
        // Forma própria do item (`highlight.shape`): no lugar da fatia, uma caixa dessa forma
        // centrada no item, do tamanho que cabe na fatia. `none`: sem caixa (só ícone e rótulo).
        let own_shape = self.highlight(i).shape;
        let path = match own_shape {
            None => path.finish(),
            Some(ItemShape::None) => None,
            Some(shape) => {
                let ring = (layout.outer_radius - layout.inner_radius) * grow;
                let side = 0.85 * ring.min(anchor_r * (step - 2.0 * gap));
                shape_path(
                    shape,
                    (anchor_x - side / 2.0, anchor_y - side / 2.0, side, side),
                    side * 0.22,
                    side / 8.0,
                    i,
                )
            }
        };
        if let Some(path) = path {
            pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
        }
        if let Some(icon) = icon {
            self.draw_item_icon(
                pixmap,
                icon,
                i,
                focused,
                (anchor_x, anchor_y - 15.0 * layout.scale * grow),
                alpha,
                transform,
                icon_ms,
            );
        }
        if let Some(text) = self.label_text(i, label) {
            let shift = if icon.is_some() { 19.0 } else { 0.0 };
            let color = if focused {
                self.theme.label.focus_color
            } else {
                self.theme.label.color
            };
            let mut at = [Point::from_xy(
                anchor_x,
                anchor_y + shift * layout.scale * grow,
            )];
            transform.map_points(&mut at);
            self.classic_label(
                pixmap,
                &text,
                (at[0].x, at[0].y),
                layout.scale,
                color,
                alpha * min_axis(&transform).min(1.0),
            );
        }
        if let Some(custom) = self.custom_badge(i) {
            let mut at = [Point::from_xy(
                anchor_x + 22.0 * layout.scale * grow,
                anchor_y - 26.0 * layout.scale * grow,
            )];
            transform.map_points(&mut at);
            self.draw_badge(
                pixmap,
                i,
                Some(custom),
                (at[0].x, at[0].y),
                layout.scale * grow,
                alpha * min_axis(&transform).min(1.0),
            );
        }
    }

    /// Rótulo quebrado em até 3 linhas centradas em `(cx, cy)` (visual original).
    fn classic_label(
        &self,
        pix: &mut PixmapMut,
        text: &str,
        (cx, cy): (f32, f32),
        scale: f32,
        color: Rgba,
        alpha: f32,
    ) {
        let Some(face) = self.label.as_ref() else {
            return;
        };
        let size = self.theme.label.size * scale;
        let width = 96.0 * scale;
        let mut lines = vec![String::new()];
        for word in text.split_whitespace() {
            if let Some(line) = lines.last_mut() {
                let candidate = if line.is_empty() {
                    word.to_owned()
                } else {
                    format!("{line} {word}")
                };
                if text_width(face, &candidate, size) > width && !line.is_empty() {
                    lines.push(word.to_owned());
                } else {
                    *line = candidate;
                }
            }
        }
        if lines.len() > 3 {
            lines.truncate(3);
            if let Some(last) = lines.last_mut() {
                last.push('…');
            }
        }
        let line_count = lines.len();
        for (row, line) in lines.iter_mut().enumerate() {
            while text_width(face, line, size) > width {
                line.pop();
                if line.is_empty() {
                    break;
                }
            }
            let x = cx - text_width(face, line, size) / 2.0;
            let baseline =
                cy + (row as f32 - (line_count as f32 - 1.0) / 2.0) * 17.0 * scale + 5.0 * scale;
            blit_line(
                pix,
                face,
                line,
                x,
                baseline,
                size,
                color.rgb(),
                text_alpha(color, alpha),
            );
        }
    }

    /// Botão de voltar no centro: disco com as cores das fatias e uma seta para a esquerda.
    fn classic_back(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        hovered: bool,
        grow: f32,
        ease: f32,
        transform: Transform,
    ) {
        let (cx, cy) = layout.center;
        let s = layout.scale * grow;
        let c = if hovered {
            self.focus_color(0)
        } else {
            self.theme.center.fill
        };
        let mut paint = Paint::default();
        paint.set_color_rgba8(c.r, c.g, c.b, (f32::from(c.a) * ease) as u8);
        // Um pouco menor que o furo do anel, para o vão entre o disco e as fatias aparecer.
        if let Some(disc) = PathBuilder::from_circle(cx, cy, layout.inner_radius * grow - 5.0 * s) {
            pix.fill_path(&disc, &paint, FillRule::Winding, transform, None);
        }
        let arrow = self.theme.center.text;
        paint.set_color_rgba8(arrow.r, arrow.g, arrow.b, (f32::from(arrow.a) * ease) as u8);
        draw_arrow(pix, cx, cy, s, &paint, transform);
    }

    /// Ícone do item, na cor do tema quando `tint_icons` e o ícone é de uma cor só.
    #[allow(clippy::too_many_arguments)] // Item, estado, posição, opacidade, transformação e ciclo.
    fn draw_item_icon(
        &self,
        pix: &mut PixmapMut,
        icon: &RadialIcon,
        index: usize,
        focused: bool,
        (x, y): (f32, f32),
        alpha: f32,
        transform: Transform,
        icon_ms: Option<f32>,
    ) {
        let icon = if focused {
            icon.focused_glyph.as_deref().unwrap_or(icon)
        } else {
            icon
        };
        // Ciclo de foco do glyph próprio: em pixel, o glyph do cache anda em passos inteiros;
        // no vetor, só o quadro do ciclo é rasterizado de novo. Fora do ciclo, o cache.
        if let (true, Some(ms), Some(src)) = (focused, icon_ms, icon.source()) {
            let k = self.time_scale;
            if let Some(dy) = glyphs::pixel_focus_offset(icon.width(), src.style, ms, k) {
                draw_icon(pix, icon, x, y + dy, alpha, transform);
                return;
            }
            if let Some(frame) =
                glyphs::render_focus_frame(src.name, icon.width(), src.style, src.color, ms, k)
                    .and_then(RadialIcon::from_frame)
            {
                draw_icon(pix, &frame, x, y, alpha, transform);
                return;
            }
        }
        let theme = self.item_theme(index);
        if icon.own_glyph || !theme.item.tint_icons || !monochrome(icon) {
            draw_icon(pix, icon, x, y, alpha, transform);
            return;
        }
        let color = if focused {
            theme
                .item_focus
                .icon
                .get(index)
                .copied()
                .unwrap_or(theme.item.icon)
        } else {
            theme.item.icon
        };
        if let Some(tinted) = tinted(icon, color) {
            draw_icon(pix, &tinted, x, y, alpha, transform);
        }
    }

    // ----------------------------------------------------------------------- temas do canvas

    /// Menu com os movimentos da versão (todos os estilos, as fatias também): abertura e
    /// fechamento por alvo, foco e seleção no item em foco, onda e loop.
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    fn moved_menu(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        moment: Moment,
        live: Option<Live>,
    ) {
        let n = layout.n_items;
        let looks: Looks = match moment {
            Moment::Open(ms) => {
                // 0 ou menos (ou inválido): nada ainda.
                if ms.is_nan() || ms <= 0.0 {
                    return;
                }
                self.timeline.looks(Moment::Open(ms), n)
            }
            Moment::Close(ms) => {
                let ms = if ms.is_finite() {
                    ms.max(0.0)
                } else {
                    f32::MAX
                };
                if ms >= self.timeline.close_total(n) {
                    // A seleção pode durar mais que o fechamento: o resto não aparece mais.
                    return;
                }
                self.timeline.looks(Moment::Close(ms), n)
            }
        };
        if looks.still && self.pulse.is_none() {
            self.still_menu(pix, layout, labels, icons, hovered, back, live);
            return;
        }
        let s = layout.scale;
        let unit = ANIM_K * s;
        let center = layout.center;
        let menu_t = target_transform(&looks.menu.xf, center, (0.0, 0.0), unit);
        let menu_a = looks.menu.opacity;
        if menu_a <= 0.0 || degenerate(&menu_t) {
            return;
        }
        // Fundo e anel.
        let ring_t = menu_t.pre_concat(target_transform(&looks.ring.xf, center, (0.0, 0.0), unit));
        let ring_a = menu_a * looks.ring.opacity;
        let ring_on = ring_a > 0.0 && !degenerate(&ring_t);
        if ring_on && !self.backdrop_apart {
            self.draw_backdrop(pix, layout, ring_a, 1.0, ring_t);
            self.draw_focus(pix, layout, hovered, ring_a, ring_t);
        }
        let moved = |i: usize| MovedItem {
            index: i,
            looks: looks
                .items
                .get(i)
                .copied()
                .unwrap_or((Look::STILL, Look::STILL)),
            menu: (menu_t, menu_a),
            hovered,
            live,
        };
        // A sombra de cada pílula, onde e do tamanho que a pílula está agora; a da pílula em foco
        // por último, como o item dela (e como no menu parado).
        if self.shadows_on_items() {
            let order = (0..n)
                .filter(|i| hovered != Some(*i))
                .chain(hovered.filter(|h| *h < n));
            for i in order {
                self.item_shadow(pix, layout, moved(i));
            }
        }
        if ring_on {
            self.draw_ring(pix, layout, hovered, ring_a, 1.0, ring_t);
        }
        // O item em foco por último, por cima dos vizinhos (sombra, escala, halo).
        let order = (0..n)
            .filter(|i| hovered != Some(*i))
            .chain(hovered.filter(|h| *h < n));
        let mut scratch = self.scratch.borrow_mut();
        for i in order {
            self.moved_item(pix, &mut scratch.filter, layout, labels, icons, moved(i));
        }
        drop(scratch);
        // A onda da seleção (no fechamento ou no piscar de confirmação de um item que fica aberto).
        let burst = hovered
            .filter(|h| *h < n)
            .zip(live.and_then(|l| l.select_ms))
            .or_else(|| self.pulse.filter(|(idx, _)| *idx < n));
        if let Some((h, ms)) = burst
            && let Some((scale, op)) = self.ambient.burst(ms)
        {
            let (x, y) = self.anchor(layout, h, 1.0);
            if let Some(c) = PathBuilder::from_circle(x, y, (32.0 - 1.5) * unit) {
                let t = menu_t.pre_concat(
                    Transform::from_translate(x, y)
                        .pre_scale(scale, scale)
                        .pre_translate(-x, -y),
                );
                stroke(
                    pix,
                    &c,
                    self.theme.palette.accent,
                    menu_a * op,
                    3.0 * unit,
                    &[],
                    t,
                );
            }
        }
        if let Some(back_hovered) = back {
            let center_t =
                menu_t.pre_concat(target_transform(&looks.center.xf, center, (0.0, 0.0), unit));
            self.moved_center(
                pix,
                layout,
                back_hovered,
                menu_a * looks.center.opacity,
                center_t,
            );
        }
        self.menu_effects(pix, layout, &looks.menu, unit);
    }

    /// Botão de voltar no centro, no estilo do tema.
    fn moved_center(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        back_hovered: bool,
        alpha: f32,
        t: Transform,
    ) {
        if alpha <= 0.0 || degenerate(&t) {
            return;
        }
        if self.classic() {
            self.classic_back(pix, layout, back_hovered, 1.0, alpha, t);
        } else {
            self.draw_center(pix, layout, back_hovered, alpha, 1.0, t);
        }
    }

    /// Um item com os movimentos da versão: abertura ou fechamento (`item.looks`), dentro da
    /// transformação do menu, e o foco e a seleção se for o item em foco. `layer` é o rascunho
    /// do filtro, reaproveitado entre itens e quadros.
    fn moved_item(
        &self,
        pix: &mut PixmapMut,
        layer: &mut Option<tiny_skia::Pixmap>,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        item: MovedItem,
    ) {
        let i = item.index;
        let focused = item.hovered == Some(i);
        let classic = self.classic();
        let s = layout.scale;
        let (x, y) = self.anchor(layout, i, 1.0);
        let (t, alpha, filter) = self.item_motion(layout, item);
        if alpha <= 0.0 || degenerate(&t) {
            return;
        }
        let live = item.live;
        let label = labels.get(i).copied().unwrap_or("");
        let icon = icons.get(i).copied().flatten();
        // Caixa do item com folga para o rótulo (até 83 px de meia largura com o rótulo
        // dentro; embaixo, ~40 px abaixo da forma) e o halo; nas fatias, a caixa da fatia.
        let around = if classic {
            Some(self.slice_box(layout, i, 1.0, t))
        } else {
            let mut at = [Point::from_xy(x, y)];
            t.map_points(&mut at);
            let grow = t.sx.hypot(t.ky).max(t.kx.hypot(t.sy)).max(1.0);
            let item_half = self.theme.item.size * 0.5 * grow;
            Some((
                (at[0].x, at[0].y),
                item_half.max(83.0) * s,
                (item_half + 40.0) * s,
            ))
        };
        // Só o item em foco tem ciclo do ícone; os outros (e os das camadas paradas) usam o
        // glyph do cache.
        let icon_ms = live.filter(|_| focused).map(|l| l.focus_ms);
        let draw = |p: &mut PixmapMut| {
            if classic && self.item_look(i).is_none() {
                self.classic_slice(p, layout, i, label, icon, focused, 1.0, alpha, t, icon_ms);
            } else {
                self.draw_item(p, layout, i, label, icon, focused, alpha, t, icon_ms);
            }
        };
        self.draw_filtered(pix, layer, filter, around, s, draw);
    }

    /// Transformação, opacidade e filtro do item: o movimento do menu, os alvos da versão e,
    /// em foco, o ciclo do foco e a seleção.
    fn item_motion(&self, layout: &RadialLayout, item: MovedItem) -> (Transform, f32, Filter) {
        let MovedItem {
            index: i,
            looks: (outer, inner),
            menu: (menu_t, menu_a),
            hovered,
            live,
        } = item;
        let s = layout.scale;
        let unit = ANIM_K * s;
        let center = layout.center;
        let (x, y) = self.anchor(layout, i, 1.0);
        let d = (center.0 - x, center.1 - y);
        let focused = hovered == Some(i);
        let ((extra_t, extra_a), extra_f) = self.focus_extra(focused, live, (x, y), s);
        let ((pulse_t, pulse_a), pulse_f) = self.pulse_extra(i, (x, y), s);
        let t = menu_t
            .pre_concat(target_transform(&outer.xf, center, d, unit))
            .pre_concat(target_transform(&inner.xf, (x, y), d, unit))
            .pre_concat(extra_t)
            .pre_concat(pulse_t);
        let alpha = menu_a * outer.opacity * inner.opacity * extra_a * pulse_a;
        (t, alpha, inner.filter.then(extra_f).then(pulse_f))
    }

    /// O que a versão do fundo põe atrás da pílula de `item` (sombra, halo, tecla, adesivo…),
    /// com o movimento dela e, em foco, crescido e subido como em [`Skin::draw_item`].
    fn item_shadow(&self, pix: &mut PixmapMut, layout: &RadialLayout, item: MovedItem) {
        let (t, alpha, _) = self.item_motion(layout, item);
        if alpha <= 0.0 || degenerate(&t) {
            return;
        }
        let theme = self.item_theme(item.index);
        let s = layout.scale;
        let (grow, lift) = if item.hovered == Some(item.index) {
            (theme.item_focus.scale, theme.item_focus.lift * s)
        } else {
            (1.0, 0.0)
        };
        let (x, y) = self.anchor(layout, item.index, 1.0);
        let side = theme.item.size * s * grow;
        let pill = backdrops::PillBox {
            index: item.index,
            center: (x, y + lift),
            size: (side, side),
        };
        let items = self.item_geoms(layout);
        let ctx = self.backdrop_ctx(layout, alpha, &items);
        let (mode, letter) = (self.backdrop_mode, self.backdrop_letter);
        backdrops::draw_pill(pix, &ctx, mode, letter, pill, t);
    }

    /// A versão do fundo põe algo atrás de cada pílula ([`backdrops::per_pill`]): vai com a
    /// pílula, e não no fundo. No visual original, as fatias se encostam e tudo fica no
    /// fundo, parado. Com o fundo à parte (a fusão), vai no fundo, em repouso.
    fn shadows_per_item(&self) -> bool {
        !self.classic()
            && backdrops::per_pill(&self.theme.family, self.backdrop_mode, self.backdrop_letter)
    }

    /// Com o menu parado, as sombras das pílulas vão no próprio fundo, por baixo do loop (como
    /// a sombra genérica antes de ir com cada pílula), menos nas versões cujo fundo segue o
    /// foco: o que segue o foco fica entre o fundo e as sombras.
    fn shadows_in_ground(&self) -> bool {
        self.shadows_on_items()
            && !backdrops::follows_focus(
                &self.theme.family,
                self.backdrop_mode,
                self.backdrop_letter,
            )
    }

    /// O quadro desenha o que vai atrás de cada pílula junto dela ([`Skin::shadows_per_item`]).
    fn shadows_on_items(&self) -> bool {
        !self.backdrop_apart && self.shadows_per_item()
    }

    /// Caixa (centro, meia largura, meia altura) de uma fatia do visual original sob `t`: o
    /// setor (amostrado nas bordas) e o rótulo, que vai sem transformação para onde o ponto
    /// de referência foi.
    fn slice_box(
        &self,
        layout: &RadialLayout,
        i: usize,
        grow: f32,
        t: Transform,
    ) -> ((f32, f32), f32, f32) {
        let (cx, cy) = layout.center;
        let step = TAU / layout.n_items.max(1) as f32;
        let angle = i as f32 * step - FRAC_PI_2;
        let mut points = Vec::with_capacity(20);
        for j in 0..=8 {
            let a = angle - step / 2.0 + j as f32 * step / 8.0;
            for r in [layout.inner_radius, layout.outer_radius] {
                points.push(Point::from_xy(
                    cx + r * grow * a.cos(),
                    cy + r * grow * a.sin(),
                ));
            }
        }
        let anchor = self.anchor(layout, i, grow);
        let mut label = [Point::from_xy(anchor.0, anchor.1)];
        t.map_points(&mut points);
        t.map_points(&mut label);
        let s = layout.scale;
        let (lw, lh) = (83.0 * s, 60.0 * s);
        let (mut x0, mut y0) = (label[0].x - lw, label[0].y - lh);
        let (mut x1, mut y1) = (label[0].x + lw, label[0].y + lh);
        for p in &points {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        (
            ((x0 + x1) / 2.0, (y0 + y1) / 2.0),
            (x1 - x0) / 2.0,
            (y1 - y0) / 2.0,
        )
    }

    /// Menu aberto e parado. Fundo, anel e itens fora de foco não mudam entre quadros: vêm
    /// das camadas guardadas ([`StillLayers`]). O fundo só se refaz com outro tamanho ou
    /// escala; o anel, os itens e o botão de voltar, quando muda o que mostram (itens da
    /// gaveta, item em foco, botão de voltar). Trocar de tema monta outro `Skin`. Por quadro:
    /// copia o fundo, desenha o loop, compõe o anel e os itens, desenha o item em foco e
    /// compõe o botão de voltar.
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `render_menu`.
    fn still_menu(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
        hovered: Option<usize>,
        back: Option<bool>,
        live: Option<Live>,
    ) {
        let n = layout.n_items;
        let base = still_base(pix, layout);
        let key = StillKey::new(labels, icons, hovered, back);
        let mut scratch = self.scratch.borrow_mut();
        let Scratch { filter, still, .. } = &mut *scratch;
        if still.as_ref().is_none_or(|l| l.base != base) {
            *still = self.still_base_layers(base, layout);
        }
        let Some(layers) = still.as_mut() else {
            return;
        };
        // A versão (ou o fundo à parte) muda onde ficam as sombras paradas.
        if layers.key.as_ref() != Some(&key) || layers.ground.is_some() != self.shadows_in_ground()
        {
            self.still_body(layers, key, layout, labels, icons);
        }
        let width = pix.width() as usize;
        if self.backdrop_apart {
            pix.fill(Color::TRANSPARENT);
        } else {
            let ground = layers.ground.as_ref().unwrap_or(&layers.backdrop);
            pix.data_mut().copy_from_slice(ground.data());
            self.draw_focus(pix, layout, hovered, 1.0, Transform::identity());
        }
        // Com as sombras paradas no fundo, a da pílula em foco vai junto delas, sob o loop.
        let in_ground = layers.ground.is_some();
        if in_ground {
            self.focused_shadow(pix, layers, layout, hovered, live);
        }
        // O loop: por trás do anel e dos itens.
        if let (Some((kind, k)), Some(ms)) = (self.ambient.ambient, live.and_then(|l| l.loop_ms)) {
            let ctx = LoopCtx {
                center: layout.center,
                unit: ANIM_K * layout.scale,
                accent: self.theme.palette.accent,
                face: self.base.as_ref(),
            };
            ambient::draw_loop(pix, kind, ms - self.open_animation_ms(n), k, &ctx);
        }
        if !in_ground {
            self.focused_shadow(pix, layers, layout, hovered, live);
        }
        if let Some(r) = layers.body_region {
            over_region(pix.data_mut(), layers.body.data(), width, r);
        }
        if let Some(h) = hovered.filter(|h| *h < n) {
            let item = MovedItem {
                index: h,
                looks: (Look::STILL, Look::STILL),
                menu: (Transform::identity(), 1.0),
                hovered,
                live,
            };
            self.moved_item(pix, filter, layout, labels, icons, item);
        }
        if let Some(r) = layers.top_region {
            over_region(pix.data_mut(), layers.top.data(), width, r);
        }
    }

    /// A sombra da pílula em foco, que cresce com ela (as outras estão nas camadas paradas).
    /// Com o foco parado, fica numa camada guardada e o quadro só a compõe.
    fn focused_shadow(
        &self,
        pix: &mut PixmapMut,
        layers: &mut StillLayers,
        layout: &RadialLayout,
        hovered: Option<usize>,
        live: Option<Live>,
    ) {
        let Some(h) = hovered.filter(|h| *h < layout.n_items && self.shadows_on_items()) else {
            return;
        };
        let item = MovedItem {
            index: h,
            looks: (Look::STILL, Look::STILL),
            menu: (Transform::identity(), 1.0),
            hovered,
            live,
        };
        let (t, alpha, _) = self.item_motion(layout, item);
        let key = focus_shadow_key(h, t, alpha);
        let stable = layers.focus_shadow_last.replace(key) == Some(key);
        if stable && layers.focus_shadow_key != Some(key) {
            (layers.focus_shadow_key, layers.focus_shadow_region) = (None, None);
            if let Some(layer) = reuse(&mut layers.focus_shadow, pix.width(), pix.height()) {
                layer.fill(Color::TRANSPARENT);
                self.item_shadow(&mut layer.as_mut(), layout, item);
                layers.focus_shadow_region = content_region(layer);
                layers.focus_shadow_key = Some(key);
            }
        }
        if layers.focus_shadow_key != Some(key) {
            // Foco mudando (ou sem memória para a camada): direto no quadro.
            self.item_shadow(pix, layout, item);
        } else if let (Some(layer), Some(r)) = (&layers.focus_shadow, layers.focus_shadow_region) {
            let width = pix.width() as usize;
            over_region(pix.data_mut(), layer.data(), width, r);
        }
    }

    /// Camadas novas para o tamanho e as medidas `base`: o fundo desenhado, o resto vazio.
    fn still_base_layers(&self, base: StillBase, layout: &RadialLayout) -> Option<StillLayers> {
        let (w, h) = base.0;
        let mut backdrop = tiny_skia::Pixmap::new(w, h)?;
        let id = Transform::identity();
        self.draw_backdrop(&mut backdrop.as_mut(), layout, 1.0, 1.0, id);
        Some(StillLayers {
            base,
            backdrop,
            key: None,
            body: tiny_skia::Pixmap::new(w, h)?,
            body_region: None,
            top: tiny_skia::Pixmap::new(w, h)?,
            top_region: None,
            focus_shadow: None,
            focus_shadow_region: None,
            focus_shadow_key: None,
            focus_shadow_last: None,
            ground: None,
        })
    }

    /// Redesenha o anel, os itens fora de foco e o botão de voltar para `key`, nos mesmos
    /// buffers (só a caixa do que havia antes é limpa).
    fn still_body(
        &self,
        layers: &mut StillLayers,
        key: StillKey,
        layout: &RadialLayout,
        labels: &[&str],
        icons: &[Option<&RadialIcon>],
    ) {
        let width = layers.body.width() as usize;
        if let Some(r) = layers.body_region.take() {
            motion::clear(layers.body.data_mut(), width, r);
        }
        if let Some(r) = layers.top_region.take() {
            motion::clear(layers.top.data_mut(), width, r);
        }
        let id = Transform::identity();
        let hovered = key.hovered;
        let still = |i: usize| MovedItem {
            index: i,
            looks: (Look::STILL, Look::STILL),
            menu: (id, 1.0),
            hovered,
            live: None,
        };
        // As sombras das pílulas fora de foco, por baixo do anel (a do foco é por quadro): no
        // fundo, quando nada vai entre os dois; senão, no corpo.
        let mut ground = None;
        if self.shadows_in_ground() {
            let (w, h) = (layers.backdrop.width(), layers.backdrop.height());
            if let Some(g) = reuse(&mut layers.ground, w, h) {
                g.data_mut().copy_from_slice(layers.backdrop.data());
                ground = Some(g);
            }
        }
        if self.shadows_on_items() {
            let target = match ground {
                Some(g) => g,
                None => &mut layers.body,
            };
            for i in (0..layout.n_items).filter(|i| hovered != Some(*i)) {
                self.item_shadow(&mut target.as_mut(), layout, still(i));
            }
        }
        if !self.shadows_in_ground() {
            layers.ground = None;
        }
        self.draw_ring(&mut layers.body.as_mut(), layout, hovered, 1.0, 1.0, id);
        // Fora de foco e parados, os itens não têm filtro: o rascunho nem é usado.
        let mut no_layer = None;
        for i in (0..layout.n_items).filter(|i| hovered != Some(*i)) {
            let body = &mut layers.body.as_mut();
            self.moved_item(body, &mut no_layer, layout, labels, icons, still(i));
        }
        layers.body_region = content_region(&layers.body);
        if let Some(back_hovered) = key.back {
            self.moved_center(&mut layers.top.as_mut(), layout, back_hovered, 1.0, id);
            layers.top_region = content_region(&layers.top);
        }
        layers.key = Some(key);
    }

    /// Filtro e recorte do menu inteiro (o quadro só tem o menu): brilho, matiz, desfoque e
    /// recorte em íris, varredura ou cortina.
    fn menu_effects(&self, pix: &mut PixmapMut, layout: &RadialLayout, menu: &Look, unit: f32) {
        let (w, h) = (pix.width(), pix.height());
        let width = w as usize;
        let all = Region::full(w, h);
        let f: Filter = menu.filter;
        if !f.is_none() {
            motion::color_matrix(pix.data_mut(), width, all, f.hue, f.brightness);
            let blur = (f.blur * unit * 3f32.sqrt()).round().max(0.0) as usize;
            motion::blur(pix.data_mut(), width, all, blur);
        }
        if let Some(clip) = menu.clip {
            let clip = match clip {
                Clip::Circle(r) => Clip::Circle(r * unit),
                inset => inset,
            };
            motion::clip(pix.data_mut(), width, h as usize, clip, layout.center);
        }
    }

    /// Meio lado do disco ou do painel (estilos `disc` e `panel`), em px na escala 1: cobre o
    /// item e, com rótulo embaixo, o rótulo também.
    fn plate_half(&self) -> f32 {
        let t = &self.theme;
        let below =
            t.label.content != LabelContent::None && t.label.position == LabelPosition::Below;
        let reach = t.item.size / 2.0 + if below { 30.0 } else { 8.0 };
        ITEM_RADIUS + PLATE_MARGIN.max(reach)
    }

    /// Fundo do tema no modo e na versão em vigor ([`crate::backdrops`]), crescido `scale`
    /// vezes em volta do centro, sem as sombras que vão junto de cada pílula
    /// ([`Skin::shadows_per_item`]). `true` se algo foi desenhado.
    fn draw_backdrop(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        alpha: f32,
        scale: f32,
        transform: Transform,
    ) -> bool {
        // A versão que põe algo atrás de cada pílula não tem outro fundo.
        if self.shadows_per_item() {
            return false;
        }
        self.draw_backdrop_all(pix, layout, alpha, scale, transform)
    }

    /// Como [`Skin::draw_backdrop`], com as sombras das pílulas em repouso.
    fn draw_backdrop_all(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        alpha: f32,
        scale: f32,
        transform: Transform,
    ) -> bool {
        let (cx, cy) = layout.center;
        let transform = if scale == 1.0 {
            transform
        } else {
            transform.pre_concat(
                Transform::from_translate(cx, cy)
                    .pre_scale(scale, scale)
                    .pre_translate(-cx, -cy),
            )
        };
        let items = self.item_geoms(layout);
        let ctx = self.backdrop_ctx(layout, alpha, &items);
        backdrops::draw(
            pix,
            &ctx,
            self.backdrop_mode,
            self.backdrop_letter,
            transform,
        )
    }

    /// A parte do fundo que acompanha o item em foco, só nas versões que a têm.
    fn draw_focus(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        focused: Option<usize>,
        alpha: f32,
        transform: Transform,
    ) {
        let (mode, letter) = (self.backdrop_mode, self.backdrop_letter);
        if !backdrops::follows_focus(&self.theme.family, mode, letter) {
            return;
        }
        let items = self.item_geoms(layout);
        let ctx = self.backdrop_ctx(layout, alpha, &items);
        // A pílula em foco como o menu a desenha (Skin::item_shadow): crescida e subida.
        let s = layout.scale;
        let focus = &self.theme.item_focus;
        let pill = focused.filter(|&i| i < items.len()).map(|index| {
            let (x, y) = self.anchor(layout, index, 1.0);
            let side = self.theme.item.size * s * focus.scale;
            backdrops::PillBox {
                index,
                center: (x, y + focus.lift * s),
                size: (side, side),
            }
        });
        backdrops::draw_focus(pix, &ctx, mode, letter, pill, transform);
    }

    /// Centro, ângulo e tamanho em repouso de cada item, para o fundo.
    fn item_geoms(&self, layout: &RadialLayout) -> Vec<ItemGeom> {
        let n = layout.n_items;
        let s = layout.scale;
        let (cx, cy) = layout.center;
        let side = self.theme.item.size * s;
        (0..n)
            .map(|i| {
                let angle = i as f32 * TAU / n as f32 - FRAC_PI_2;
                if self.classic() {
                    // A fatia: no meio da coroa, com a espessura dela.
                    let mid = (layout.inner_radius + layout.outer_radius) / 2.0;
                    let depth = layout.outer_radius - layout.inner_radius;
                    let width = mid * TAU / n as f32;
                    ItemGeom {
                        center: (cx + mid * angle.cos(), cy + mid * angle.sin()),
                        angle,
                        size: (width, depth),
                    }
                } else {
                    ItemGeom {
                        center: self.anchor(layout, i, 1.0),
                        angle,
                        size: (side, side),
                    }
                }
            })
            .collect()
    }

    /// Medidas do fundo para `layout`.
    fn backdrop_ctx<'a>(
        &'a self,
        layout: &RadialLayout,
        alpha: f32,
        items: &'a [ItemGeom],
    ) -> BackdropCtx<'a> {
        let s = layout.scale;
        // Disco: pelo menos 8 px além do disco ou do painel, sem passar do tile.
        let plate = (layout.outer_radius / s)
            .max(self.plate_half() + 8.0)
            .min(layout.center.0 / s - 2.0)
            * s;
        let (inner, outer) = if self.classic() {
            (layout.inner_radius, layout.outer_radius)
        } else {
            // A faixa dos itens, com o item em foco (que cresce) dentro.
            let half = self.theme.item.size / 2.0 * self.theme.item_focus.scale.max(1.0);
            ((ITEM_RADIUS - half) * s, (ITEM_RADIUS + half) * s)
        };
        BackdropCtx {
            center: layout.center,
            inner,
            outer,
            plate,
            scale: s,
            tile: layout.center.0 * 2.0,
            theme: &self.theme,
            items,
            panel: self.theme.ring.style == RingStyle::Panel,
            alpha,
            face: self.badge.as_ref(),
        }
    }

    /// Anel (ou cruz, disco, painel, pontos) e o realce do setor em foco.
    fn draw_ring(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        hovered: Option<usize>,
        alpha: f32,
        scale: f32,
        transform: Transform,
    ) {
        let ring = &self.theme.ring;
        let s = layout.scale;
        let (cx, cy) = layout.center;
        let r = ITEM_RADIUS * s * scale;
        let off = ring.offset * s * scale;
        let width = ring.width * s;
        let dash: Vec<f32> = ring.dash.iter().map(|d| d * s).collect();
        let step = TAU / layout.n_items.max(1) as f32;
        let sector = |i: usize| {
            let a = i as f32 * step - FRAC_PI_2;
            (a - step / 2.0, a + step / 2.0)
        };
        let two = !ring.inner_color.is_transparent();
        match ring.style {
            RingStyle::Slices | RingStyle::None => {}
            RingStyle::Ring => {
                if let Some(i) = hovered
                    && !ring.focus.is_transparent()
                {
                    let (a0, a1) = sector(i);
                    if two {
                        if let Some(w) = wedge(cx, cy, r - off, r + off, a0, a1) {
                            fill(pix, &w, ring.focus, alpha, transform);
                        }
                    } else if let Some(arc) = arc(cx, cy, r + off, a0 + 0.07, a1 - 0.07) {
                        let st = Stroke {
                            width: 3.0 * s,
                            line_cap: LineCap::Round,
                            ..Stroke::default()
                        };
                        pix.stroke_path(&arc, &paint(ring.focus, alpha), &st, transform, None);
                    }
                }
                if let Some(c) = PathBuilder::from_circle(cx, cy, r + off) {
                    stroke(pix, &c, ring.color, alpha, width, &dash, transform);
                }
                if two && let Some(c) = PathBuilder::from_circle(cx, cy, (r - off).max(1.0)) {
                    let inner: Vec<f32> = ring.inner_dash.iter().map(|d| d * s).collect();
                    stroke(pix, &c, ring.inner_color, alpha, width, &inner, transform);
                }
            }
            RingStyle::Dots => {
                let square = matches!(
                    self.theme.item.shape.get(0),
                    Some(ItemShape::Pixel | ItemShape::Square)
                );
                let side = width.max(2.0 * s);
                let mut normal = PathBuilder::new();
                let mut lit = PathBuilder::new();
                for k in 0..RING_DOTS {
                    let a = k as f32 * TAU / RING_DOTS as f32 - FRAC_PI_2;
                    let (x, y) = (cx + (r + off) * a.cos(), cy + (r + off) * a.sin());
                    let in_focus = hovered.is_some_and(|i| {
                        let d = (a - (i as f32 * step - FRAC_PI_2)).rem_euclid(TAU);
                        d.min(TAU - d) < step / 2.0
                    });
                    let pb = if in_focus && !ring.focus.is_transparent() {
                        &mut lit
                    } else {
                        &mut normal
                    };
                    if square {
                        if let Some(rect) =
                            Rect::from_xywh(x - side / 2.0, y - side / 2.0, side, side)
                        {
                            pb.push_rect(rect);
                        }
                    } else {
                        pb.push_circle(x, y, side / 2.0);
                    }
                }
                if let Some(p) = normal.finish() {
                    fill(pix, &p, ring.color, alpha, transform);
                }
                if let Some(p) = lit.finish() {
                    fill(pix, &p, ring.focus, alpha, transform);
                }
            }
            RingStyle::Cross => {
                let len = r + CROSS_MARGIN * s * scale;
                let w = width.max(1.0);
                let mut pb = PathBuilder::new();
                if let Some(h) = Rect::from_xywh(cx - len, cy - w / 2.0, 2.0 * len, w) {
                    pb.push_rect(h);
                }
                if let Some(v) = Rect::from_xywh(cx - w / 2.0, cy - len, w, 2.0 * len) {
                    pb.push_rect(v);
                }
                if let Some(p) = pb.finish() {
                    fill(pix, &p, ring.color, alpha, transform);
                }
            }
            RingStyle::Disc | RingStyle::Panel => {
                if backdrops::replaces_plate(
                    &self.theme.family,
                    self.backdrop_mode,
                    self.backdrop_letter,
                ) {
                    return;
                }
                let mut half = self.plate_half() * s * scale;
                // O prato é o disco do fundo: só vale inteiro no modo disco. No anel, fica
                // recortado na faixa (a moldura, no painel); nas pílulas, não aparece.
                let hole = match self.backdrop_mode {
                    BackdropMode::Disco => None,
                    BackdropMode::Pilulas => return,
                    BackdropMode::Anel => {
                        let (inner, outer) =
                            backdrops::ring_band(&self.backdrop_ctx(layout, 1.0, &[]));
                        half = half.min(outer * scale);
                        Some((inner * scale).min(half))
                    }
                };
                let bw = ring.border_width * s;
                let panel = ring.style == RingStyle::Panel;
                let outline = |pb: &mut PathBuilder, r: f32, dy: f32, radius: f32| {
                    if r <= 0.0 {
                        return;
                    }
                    if panel {
                        let side = 2.0 * r;
                        let radius = radius.clamp(0.0, r);
                        if let Some(p) = rounded_rect(cx - r, cy - r + dy, side, side, radius) {
                            pb.push_path(&p);
                        }
                    } else {
                        pb.push_circle(cx, cy + dy, r);
                    }
                };
                // O prato recuado `inset` para dentro (por fora e, no anel, pelo furo).
                let plate = |inset: f32, dy: f32| {
                    let mut pb = PathBuilder::new();
                    outline(&mut pb, half - inset, dy, ring.radius * s - inset);
                    if let Some(hole) = hole {
                        outline(&mut pb, hole + inset, dy, ring.radius * s + inset);
                    }
                    pb.finish()
                };
                // Com furo, a regra par-ímpar; sem ele, o prato de sempre.
                let rule = if hole.is_some() {
                    FillRule::EvenOdd
                } else {
                    FillRule::Winding
                };
                if let Some(p) = plate(0.0, 0.0) {
                    if !ring.color.is_transparent() && alpha > 0.0 {
                        pix.fill_path(&p, &paint(ring.color, alpha), rule, transform, None);
                    }
                    if !ring.shade.is_transparent() {
                        let band = 8.0 * s;
                        let raised = plate(0.0, -band);
                        let shade = Shade {
                            color: ring.shade,
                            alpha,
                            rule,
                        };
                        self.inset_shade(pix, &p, raised.as_ref(), shade, transform);
                    }
                }
                if bw > 0.0
                    && let Some(p) = plate(bw / 2.0, 0.0)
                {
                    stroke(pix, &p, ring.border, alpha, bw, &[], transform);
                }
            }
        }
    }

    /// Sombra interna na base de `shape`: a parte dela fora de `raised` (a mesma forma subida).
    fn inset_shade(
        &self,
        pix: &mut PixmapMut,
        shape: &Path,
        raised: Option<&Path>,
        shade: Shade,
        transform: Transform,
    ) {
        let Shade { color, alpha, rule } = shade;
        let (Some(raised), Some(mut mask)) = (raised, Mask::new(pix.width(), pix.height())) else {
            return;
        };
        mask.fill_path(shape, rule, true, transform);
        let b = shape.bounds();
        let mut pb = PathBuilder::new();
        if let Some(rect) = Rect::from_ltrb(
            b.left() - 2.0,
            b.top() - 2.0,
            b.right() + 2.0,
            b.bottom() + 2.0,
        ) {
            pb.push_rect(rect);
        }
        pb.push_path(raised);
        if let Some(outside) = pb.finish() {
            pix.fill_path(
                &outside,
                &paint(color, alpha),
                FillRule::EvenOdd,
                transform,
                Some(&mask),
            );
        }
    }

    #[allow(clippy::too_many_arguments)] // Item, estado, animação e transformação do menu.
    fn draw_item(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        index: usize,
        label: &str,
        icon: Option<&RadialIcon>,
        focused: bool,
        alpha: f32,
        group: Transform,
        icon_ms: Option<f32>,
    ) {
        if alpha <= 0.0 {
            return;
        }
        let own = self.item_look(index);
        let t = self.item_theme(index);
        let s = layout.scale;
        let (cx, cy) = layout.center;
        let step = TAU / layout.n_items as f32;
        let angle = index as f32 * step - FRAC_PI_2;
        let r = ITEM_RADIUS * s;
        let x = cx + r * angle.cos();
        let lift = if focused { t.item_focus.lift * s } else { 0.0 };
        let y = cy + r * angle.sin() + lift;
        let grow = if focused { t.item_focus.scale } else { 1.0 };
        // Texto e selo não escalam: somem junto quando o item achata.
        let text_alpha_k = min_axis(&group).min(1.0);
        let size = t.item.size * s * grow;
        let text = self.label_text(index, label);
        let inside = t.label.position == LabelPosition::Inside;
        let label_size = t.label.size * s;
        let label_face = own.map_or(self.label.as_ref(), |own| own.label.as_ref());
        // Rótulo dentro: a caixa acompanha o texto.
        let (w, h) = match (&text, label_face) {
            (Some(text), Some(face)) if inside => {
                let tw = text_width(
                    face,
                    &fit_line(face, text, label_size, 150.0 * s),
                    label_size,
                );
                (tw + 16.0 * s, size)
            }
            _ => (size, size),
        };
        let bbox = (x - w / 2.0, y - h / 2.0, w, h);
        let pick = |c: &toolbox_core::theme::Cycle<Rgba>| {
            c.get(index).copied().unwrap_or(Rgba::TRANSPARENT)
        };
        let highlight = self.highlight(index);
        let (fill_c, border_c, bw, shadow) = if focused {
            (
                pick(&t.item_focus.fill),
                pick(&t.item_focus.border),
                t.item_focus.border_width * s,
                &t.item_focus.shadow,
            )
        } else {
            (
                pick(&t.item.fill),
                pick(&t.item.border),
                t.item.border_width * s,
                &t.item.shadow,
            )
        };
        let fill_c = highlight.color.unwrap_or(fill_c);
        let mut shape = highlight
            .shape
            .or_else(|| t.item.shape.get(index).copied())
            .unwrap_or(ItemShape::None);
        // Cor própria num tema sem forma de item: a cor precisa de onde aparecer.
        if shape == ItemShape::None && highlight.color.is_some() {
            shape = ItemShape::Rounded;
        }
        // Sem forma própria, o foco ainda pinta a caixa (a linha em foco do Fósforo).
        if shape == ItemShape::None && focused && !fill_c.is_transparent() {
            shape = ItemShape::Square;
        }
        let radius = t.item.radius * s * grow;
        let step_px = if bw > 0.0 { bw } else { 4.0 * s };
        let path = shape_path(shape, bbox, radius, step_px, index);
        if let Some(path) = &path {
            if shadow.is_visible() {
                let sc = pick(&shadow.color);
                let moved = group.pre_translate(shadow.x * s, shadow.y * s);
                fill(pix, path, sc, alpha, moved);
            }
            if focused && !t.item_focus.halo.is_transparent() && t.item_focus.halo_width > 0.0 {
                stroke(
                    pix,
                    path,
                    t.item_focus.halo,
                    alpha,
                    2.0 * t.item_focus.halo_width * s,
                    &[],
                    group,
                );
            }
            fill(pix, path, fill_c, alpha, group);
            if !t.item.shade.is_transparent()
                && let Some(band) = shade_band(shape, bbox, radius, size * 6.0 / 64.0)
            {
                fill(pix, &band, t.item.shade, alpha, group);
            }
            if bw > 0.0 && !border_c.is_transparent() {
                let inset = (bbox.0 + bw / 2.0, bbox.1 + bw / 2.0, w - bw, h - bw);
                if let Some(edge) =
                    shape_path(shape, inset, (radius - bw / 2.0).max(0.0), bw, index)
                {
                    stroke(pix, &edge, border_c, alpha, bw, &[], group);
                }
            }
            if shape == ItemShape::Brick {
                self.draw_studs(pix, bbox, fill_c, t.item.shade, alpha, group);
            }
        }
        // Posição na tela, depois do giro do menu (texto e ícones não giram).
        let mut at = [Point::from_xy(x, y)];
        group.map_points(&mut at);
        let (sx, sy) = (at[0].x, at[0].y);
        if let Some(icon) = icon
            && !inside
        {
            self.draw_item_icon(pix, icon, index, focused, (x, y), alpha, group, icon_ms);
        }
        if let (Some(text), Some(face)) = (text, label_face) {
            let color = if focused {
                t.label.focus_color
            } else {
                t.label.color
            };
            let max = if inside { 150.0 * s } else { 110.0 * s };
            let line = fit_line(face, &text, label_size, max);
            let tw = text_width(face, &line, label_size);
            let baseline = if inside {
                sy + 0.35 * label_size
            } else {
                sy + h / 2.0 + 14.0 * s + 0.35 * label_size
            };
            blit_line(
                pix,
                face,
                &line,
                sx - tw / 2.0,
                baseline,
                label_size,
                color.rgb(),
                text_alpha(color, alpha * text_alpha_k),
            );
        }
        let custom_badge = self.custom_badge(index);
        if t.item.badge.show || custom_badge.is_some() {
            self.draw_badge(
                pix,
                index,
                custom_badge,
                (sx + w * 0.39, sy - h * 0.39),
                s,
                alpha * text_alpha_k,
            );
        }
    }

    /// Pinos da peça de montar, em cima da caixa.
    fn draw_studs(
        &self,
        pix: &mut PixmapMut,
        (x, y, w, _): (f32, f32, f32, f32),
        color: Rgba,
        shade: Rgba,
        alpha: f32,
        transform: Transform,
    ) {
        let (sw, sh) = (w * 0.25, w * 0.125);
        for left in [10.0 / 64.0, 38.0 / 64.0] {
            let sx = x + w * left;
            let r = w * 3.0 / 64.0;
            if let Some(stud) =
                corner_rect(sx, y - sh, sw, sh, [(r, r), (r, r), (0.0, 0.0), (0.0, 0.0)])
            {
                fill(pix, &stud, color, alpha, transform);
                if let Some(band) =
                    Rect::from_xywh(sx, y - sh * 0.25, sw, sh * 0.25).map(PathBuilder::from_rect)
                {
                    fill(pix, &band, shade, alpha, transform);
                }
            }
        }
    }

    fn custom_badge(&self, index: usize) -> Option<&str> {
        self.item_badges
            .get(index)
            .and_then(Option::as_deref)
            .filter(|text| !text.is_empty())
    }

    /// Selo com o número do item no canto de cima à direita (atalho de teclado ou contagem de
    /// janelas quando `custom` é `Some`). Com `custom = None`, mantém exatamente o selo fixo
    /// do menu normal (`side = 20`, raio `5`).
    fn draw_badge(
        &self,
        pix: &mut PixmapMut,
        index: usize,
        custom: Option<&str>,
        (bx, by): (f32, f32),
        s: f32,
        alpha: f32,
    ) {
        let own = self.item_look(index);
        let theme = self.item_theme(index);
        let badge = &theme.item.badge;
        let Some(text) = custom else {
            let side = 20.0 * s;
            if let Some(path) = rounded_rect(bx - side / 2.0, by - side / 2.0, side, side, 5.0 * s)
            {
                fill(pix, &path, badge.fill, alpha, Transform::identity());
            }
            let Some(face) = own.map_or(self.badge.as_ref(), |own| own.badge.as_ref()) else {
                return;
            };
            let size = badge.size * s;
            let text = (index + 1).to_string();
            let tw = text_width(face, &text, size);
            blit_line(
                pix,
                face,
                &text,
                bx - tw / 2.0,
                by + 0.35 * size,
                size,
                badge.text.rgb(),
                text_alpha(badge.text, alpha),
            );
            return;
        };
        let fill_color = if badge.fill.is_transparent() {
            theme.palette.accent
        } else {
            badge.fill
        };
        let text_color = if badge.fill.is_transparent() {
            let lum = 0.2126 * f32::from(fill_color.r)
                + 0.7152 * f32::from(fill_color.g)
                + 0.0722 * f32::from(fill_color.b);
            if lum > 140.0 {
                Rgba::new(17, 19, 24, 255)
            } else {
                Rgba::new(255, 255, 255, 255)
            }
        } else {
            badge.text
        };
        let face = own
            .map_or(self.badge.as_ref(), |own| own.badge.as_ref())
            .or(self.label.as_ref())
            .or(self.base.as_ref());
        let size = if badge.size > 0.0 {
            badge.size * s
        } else {
            11.0 * s
        };
        let tw = face.map_or(0.0, |f| text_width(f, text, size));
        let h = 20.0 * s;
        let w = h.max(tw + 10.0 * s);
        if let Some(path) = rounded_rect(bx - w / 2.0, by - h / 2.0, w, h, 6.0 * s) {
            fill(pix, &path, fill_color, alpha, Transform::identity());
        }
        let Some(face) = face else {
            return;
        };
        blit_line(
            pix,
            face,
            text,
            bx - tw / 2.0,
            by + 0.35 * size,
            size,
            text_color.rgb(),
            text_alpha(text_color, alpha),
        );
    }

    /// Botão de voltar dos temas: a forma do centro com a seta.
    fn draw_center(
        &self,
        pix: &mut PixmapMut,
        layout: &RadialLayout,
        hovered: bool,
        alpha: f32,
        scale: f32,
        group: Transform,
    ) {
        let t = &self.theme;
        let s = layout.scale * scale;
        let (cx, cy) = layout.center;
        let side = BACK_SIZE * s;
        let transform = group.pre_concat(Transform::from_rotate_at(t.center.tilt_deg, cx, cy));
        let mut shape = t.center.shape;
        let fill_c = if hovered {
            t.item_focus.fill.get(0).copied().unwrap_or(t.center.fill)
        } else {
            t.center.fill
        };
        if shape == ItemShape::None && hovered {
            shape = ItemShape::Rounded;
        }
        let radius = if t.item.radius > 0.0 {
            t.item.radius * s
        } else {
            12.0 * s
        };
        let bbox = (cx - side / 2.0, cy - side / 2.0, side, side);
        if let Some(path) = shape_path(shape, bbox, radius, 4.0 * s, 2) {
            fill(pix, &path, fill_c, alpha, transform);
            let bw = t.center.border_width * s;
            if bw > 0.0 {
                let inset = (bbox.0 + bw / 2.0, bbox.1 + bw / 2.0, side - bw, side - bw);
                if let Some(edge) = shape_path(shape, inset, (radius - bw / 2.0).max(0.0), bw, 2) {
                    stroke(pix, &edge, t.center.border, alpha, bw, &[], transform);
                }
            }
        }
        let arrow = if hovered {
            t.item_focus.icon.get(0).copied().unwrap_or(t.center.text)
        } else {
            t.center.text
        };
        draw_arrow(pix, cx, cy, s, &paint(arrow, alpha), transform);
    }

    // ----------------------------------------------------------------------- texto da janela

    /// Desenha `text` numa linha com a fonte base do tema (a janela do histórico); como
    /// [`crate::draw_text`].
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `draw_text`.
    pub fn window_text(
        &self,
        pix: &mut PixmapMut,
        text: &str,
        x: f32,
        baseline: f32,
        size: f32,
        rgb: [u8; 3],
        alpha: f32,
        max_width: f32,
    ) -> f32 {
        match self.base.as_ref() {
            Some(face) => draw_text_face(pix, face, text, x, baseline, size, rgb, alpha, max_width),
            None => 0.0,
        }
    }

    /// Largura de `text` na fonte base do tema.
    pub fn window_text_width(&self, text: &str, size: f32) -> f32 {
        self.base
            .as_ref()
            .map_or(0.0, |face| text_width(face, text, size))
    }

    // ----------------------------------------------------------------------- pílulas

    fn pill_text_width(&self, label: &str) -> f32 {
        self.pill
            .as_ref()
            .map_or(0.0, |face| text_width(face, label, self.theme.pill.size))
    }

    /// Largura da faixa à esquerda (borda só à esquerda), em px lógicos.
    fn pill_strip(&self) -> f32 {
        match self.theme.pill.border_sides {
            BorderSides::Left => self.theme.pill.border_width,
            BorderSides::All => 0.0,
        }
    }

    /// Espaço do indicador da pílula de trabalho, com o vão até o rótulo.
    fn indicator_width(&self) -> f32 {
        match self.theme.pill.indicator {
            PillIndicator::Spinner | PillIndicator::Dot => 2.0 * PILL_SPIN_RADIUS + PILL_GAP,
            PillIndicator::Wave => {
                WAVE_HEIGHTS.len() as f32 * WAVE_BAR_W
                    + (WAVE_HEIGHTS.len() - 1) as f32 * WAVE_GAP
                    + PILL_GAP
            }
            PillIndicator::Progress => {
                PROGRESS_BLOCKS as f32 * PROGRESS_W
                    + (PROGRESS_BLOCKS - 1) as f32 * PROGRESS_GAP
                    + PILL_GAP
            }
            PillIndicator::None => 0.0,
        }
    }

    /// Linha de base do texto da pílula abaixo do meio, em px lógicos (5 px no tamanho 14).
    fn pill_baseline(&self) -> f32 {
        self.theme.pill.size * 5.0 / 14.0
    }

    /// Tamanho lógico (escala 1), em pixels inteiros, da pílula de trabalho com `label`. O
    /// pixmap passado a [`Skin::render_pill`] deve ter este tamanho vezes a escala, para cima.
    pub fn pill_size(&self, label: &str) -> (u32, u32) {
        let text = self.pill_text_width(label).min(PILL_MAX_TEXT);
        let width = PILL_PAD + self.indicator_width() + text + PILL_PAD + 4.0 + self.pill_strip();
        (width.ceil() as u32, PILL_HEIGHT as u32)
    }

    /// Como [`Skin::pill_size`], para os avisos ([`Skin::render_pill_notice`],
    /// [`Skin::render_pill_info`], [`Skin::render_pill_color`]).
    pub fn pill_notice_size(&self, label: &str) -> (u32, u32) {
        let text = self.pill_text_width(label).min(PILL_NOTICE_MAX_TEXT);
        let width = PILL_PAD
            + (2.0 * PILL_SPIN_RADIUS + PILL_GAP)
            + text
            + PILL_PAD
            + 4.0
            + self.pill_strip();
        (width.ceil() as u32, PILL_HEIGHT as u32)
    }

    /// Tamanho lógico (escala 1) da pílula de gravação: só as barras, sem rótulo.
    pub fn pill_recording_size(&self) -> (u32, u32) {
        let bars = ambient::bars_width(self.ambient.bars);
        (
            (bars + 2.0 * PILL_PAD + 6.0 + self.pill_strip()).ceil() as u32,
            PILL_HEIGHT as u32,
        )
    }

    /// Espaço para o medidor e o aviso de gravação, nas cores de gravação do tema.
    pub fn pill_recording_status_size(&self, label: &str) -> (u32, u32) {
        let (w, h) = self.pill_recording_size();
        let text = self.pill_text_width(label).min(PILL_NOTICE_MAX_TEXT);
        (w + (PILL_GAP + text).ceil() as u32, h)
    }

    /// A pílula de trabalho muda com o tempo (indicador animado): quem integra só precisa de
    /// novos quadros nesse caso.
    pub fn pill_animates(&self) -> bool {
        self.theme.pill.indicator != PillIndicator::None
    }

    /// Fundo da pílula na cor `color`, com a forma e a borda do tema.
    fn pill_background(&self, pix: &mut PixmapMut, color: Rgba, scale: f32) {
        let radius = self.theme.pill.radius;
        self.panel_background(pix, color, scale, radius * 2.0 >= PILL_HEIGHT, radius);
    }

    /// Fundo e borda da pílula (ou da caixa de descrição) ocupando o `pix` inteiro: cápsula, ou
    /// retângulo com cantos de `radius` px lógicos.
    fn panel_background(
        &self,
        pix: &mut PixmapMut,
        color: Rgba,
        scale: f32,
        capsule: bool,
        radius: f32,
    ) {
        let tokens = &self.theme.pill;
        let (w, h) = (pix.width() as f32, pix.height() as f32);
        let shape = |inset: f32| {
            let (x, y, w, h) = (inset, inset, w - 2.0 * inset, h - 2.0 * inset);
            if capsule {
                let radius = (h / 2.0).min(w / 2.0);
                let mut bg = PathBuilder::new();
                bg.move_to(x + radius, y);
                bg.line_to(x + w - radius, y);
                bg.quad_to(x + w, y, x + w, y + radius);
                bg.quad_to(x + w, y + h, x + w - radius, y + h);
                bg.line_to(x + radius, y + h);
                bg.quad_to(x, y + h, x, y + radius);
                bg.quad_to(x, y, x + radius, y);
                bg.close();
                bg.finish()
            } else {
                rounded_rect(x, y, w, h, (radius * scale - inset).max(0.0))
            }
        };
        let mut paint = Paint::default();
        paint.set_color_rgba8(color.r, color.g, color.b, color.a);
        if let Some(path) = shape(0.0) {
            pix.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let bw = tokens.border_width * scale;
        if bw <= 0.0 || tokens.border.is_transparent() {
            return;
        }
        match tokens.border_sides {
            BorderSides::All => {
                if let Some(path) = shape(bw / 2.0) {
                    stroke(
                        pix,
                        &path,
                        tokens.border,
                        1.0,
                        bw,
                        &[],
                        Transform::identity(),
                    );
                }
            }
            BorderSides::Left => {
                // Faixa reta à esquerda; com cantos redondos, só no trecho reto da lateral.
                let r = if capsule {
                    h / 2.0
                } else {
                    (radius * scale).min(h / 2.0)
                };
                let top = if r > bw { r } else { 0.0 };
                if let Some(strip) =
                    Rect::from_xywh(0.0, top, bw, h - 2.0 * top).map(PathBuilder::from_rect)
                {
                    fill(pix, &strip, tokens.border, 1.0, Transform::identity());
                }
            }
        }
    }

    // ----------------------------------------------------------------------- descrição

    /// Tamanho do texto da descrição: um pouco menor que o da pílula.
    fn description_text_size(&self) -> f32 {
        (self.theme.pill.size - 1.0).max(9.0)
    }

    /// Linhas da descrição com o texto em `size` px, quebradas por palavra em `max_width`. A
    /// última leva o que sobrar (o desenho corta com "…").
    fn description_lines(&self, text: &str, size: f32, max_width: f32) -> Vec<String> {
        let Some(face) = self.pill.as_ref() else {
            return Vec::new();
        };
        let mut lines: Vec<String> = Vec::new();
        let mut words = text.split_whitespace().peekable();
        while words.peek().is_some() {
            let mut line = String::new();
            if lines.len() + 1 == DESCRIPTION_MAX_LINES {
                line = words.by_ref().collect::<Vec<_>>().join(" ");
            } else {
                while let Some(word) = words.peek() {
                    let candidate = if line.is_empty() {
                        (*word).to_owned()
                    } else {
                        format!("{line} {word}")
                    };
                    if !line.is_empty() && text_width(face, &candidate, size) > max_width {
                        break;
                    }
                    line = candidate;
                    words.next();
                }
            }
            lines.push(line);
        }
        lines
    }

    /// Tamanho lógico (escala 1), em pixels inteiros, da caixa de descrição com `text`; (0, 0)
    /// sem texto. O pixmap passado a [`Skin::render_description`] deve ter este tamanho vezes a
    /// escala, para cima.
    pub fn description_size(&self, text: &str) -> (u32, u32) {
        let size = self.description_text_size();
        let lines = self.description_lines(text, size, DESCRIPTION_MAX_TEXT);
        let Some(face) = self.pill.as_ref().filter(|_| !lines.is_empty()) else {
            return (0, 0);
        };
        let widest = lines
            .iter()
            .map(|line| text_width(face, line, size))
            .fold(0.0, f32::max)
            .min(DESCRIPTION_MAX_TEXT);
        // 2 px de folga: o texto na escala da tela pode sair um pouco mais largo.
        let width = 2.0 * PILL_PAD + self.pill_strip() + widest + 2.0;
        let height = 2.0 * DESCRIPTION_PAD_Y + lines.len() as f32 * size * DESCRIPTION_LEADING;
        (width.ceil() as u32, height.ceil() as u32)
    }

    /// Caixa de descrição ocupando o `pix` inteiro, com o fundo, a borda, a fonte e as cores da
    /// pílula do tema e cantos de no máximo [`DESCRIPTION_RADIUS_MAX`].
    pub fn render_description(&self, pix: &mut PixmapMut, text: &str, scale: f32) {
        pix.fill(Color::TRANSPARENT);
        let scale = pill_scale(scale);
        let tokens = &self.theme.pill;
        let size = self.description_text_size();
        let lines = self.description_lines(text, size, DESCRIPTION_MAX_TEXT);
        let Some(face) = self.pill.as_ref().filter(|_| !lines.is_empty()) else {
            return;
        };
        let radius = tokens.radius.min(DESCRIPTION_RADIUS_MAX);
        self.panel_background(pix, tokens.fill, scale, false, radius);
        let x = (self.pill_strip() + PILL_PAD) * scale;
        let max = (pix.width() as f32 - x - PILL_PAD * scale).max(0.0);
        let leading = size * DESCRIPTION_LEADING * scale;
        for (k, line) in lines.iter().enumerate() {
            let middle = DESCRIPTION_PAD_Y * scale + (k as f32 + 0.5) * leading;
            draw_text_face(
                pix,
                face,
                line,
                x,
                (middle + size * scale * 5.0 / 14.0).round(),
                size * scale,
                tokens.text.rgb(),
                text_alpha(tokens.text, 1.0),
                max,
            );
        }
    }

    /// Texto da pílula a partir de `x`, centrado na altura.
    fn pill_label(&self, pix: &mut PixmapMut, label: &str, x: f32, color: Rgba, scale: f32) {
        let Some(face) = self.pill.as_ref() else {
            return;
        };
        let (w, h) = (pix.width() as f32, pix.height() as f32);
        let size = self.theme.pill.size * scale;
        let max = (w - x - PILL_PAD * scale).max(0.0);
        draw_text_face(
            pix,
            face,
            label,
            x,
            h / 2.0 + self.pill_baseline() * scale,
            size,
            color.rgb(),
            text_alpha(color, 1.0),
            max,
        );
    }

    /// Pílula de trabalho ocupando o `pix` inteiro: fundo, indicador e rótulo. `phase` é a
    /// posição do indicador em voltas (só a parte fracionária conta).
    pub fn render_pill(&self, pix: &mut PixmapMut, label: &str, scale: f32, phase: f32) {
        pix.fill(Color::TRANSPARENT);
        let scale = pill_scale(scale);
        let tokens = &self.theme.pill;
        self.pill_background(pix, tokens.fill, scale);
        let x0 = self.pill_strip() * scale;
        let cx = x0 + (PILL_PAD + PILL_SPIN_RADIUS) * scale;
        let cy = pix.height() as f32 / 2.0;
        let phase = phase_fract(phase);
        match tokens.indicator {
            PillIndicator::Spinner => {
                let r = PILL_SPIN_RADIUS * scale;
                let st = Stroke {
                    width: 2.5 * scale,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                // Trilho apagado e o arco por cima, girando no sentido horário.
                let mut paint = Paint::default();
                let track = tokens.track;
                paint.set_color_rgba8(track.r, track.g, track.b, track.a);
                if let Some(path) = arc_path(cx, cy, r, 0.0, 1.0) {
                    pix.stroke_path(&path, &paint, &st, Transform::identity(), None);
                }
                let accent = tokens.accent;
                paint.set_color_rgba8(accent.r, accent.g, accent.b, accent.a);
                if let Some(path) = arc_path(cx, cy, r, phase, PILL_ARC) {
                    pix.stroke_path(&path, &paint, &st, Transform::identity(), None);
                }
            }
            PillIndicator::Dot => {
                // Pulsa: some até 35 % e encolhe até 70 % no meio da volta.
                let pulse = 0.5 + 0.5 * (phase * TAU).cos();
                let r = 4.0 * scale * (0.7 + 0.3 * pulse);
                if let Some(dot) = PathBuilder::from_circle(cx, cy, r) {
                    fill(
                        pix,
                        &dot,
                        tokens.accent,
                        0.35 + 0.65 * pulse,
                        Transform::identity(),
                    );
                }
            }
            PillIndicator::Wave => {
                let mut x = x0 + PILL_PAD * scale;
                let mut pb = PathBuilder::new();
                for (k, base) in WAVE_HEIGHTS.iter().enumerate() {
                    let swing = 0.5 - 0.5 * ((phase + k as f32 * 0.13) * TAU).cos();
                    let bh = base * scale * (0.35 + 0.65 * swing);
                    if let Some(bar) = Rect::from_xywh(x, cy - bh / 2.0, WAVE_BAR_W * scale, bh) {
                        pb.push_rect(bar);
                    }
                    x += (WAVE_BAR_W + WAVE_GAP) * scale;
                }
                if let Some(p) = pb.finish() {
                    fill(pix, &p, tokens.accent, 1.0, Transform::identity());
                }
            }
            PillIndicator::Progress => {
                let filled = ((phase * (PROGRESS_BLOCKS + 1) as f32) as usize).min(PROGRESS_BLOCKS);
                let (mut on, mut off) = (PathBuilder::new(), PathBuilder::new());
                let bh = 10.0 * scale;
                for k in 0..PROGRESS_BLOCKS {
                    let x = x0 + (PILL_PAD + k as f32 * (PROGRESS_W + PROGRESS_GAP)) * scale;
                    if let Some(block) = Rect::from_xywh(x, cy - bh / 2.0, PROGRESS_W * scale, bh) {
                        if k < filled {
                            on.push_rect(block)
                        } else {
                            off.push_rect(block)
                        }
                    }
                }
                if let Some(p) = off.finish() {
                    fill(pix, &p, tokens.track, 1.0, Transform::identity());
                }
                if let Some(p) = on.finish() {
                    fill(pix, &p, tokens.accent, 1.0, Transform::identity());
                }
            }
            PillIndicator::None => {}
        }
        let x = x0 + (PILL_PAD + self.indicator_width()) * scale;
        self.pill_label(pix, label, x, tokens.text, scale);
    }

    /// Aviso de falha ocupando o `pix` inteiro (tamanho de [`Skin::pill_notice_size`]): um
    /// círculo com "!" e o texto (frase fixa, nunca conteúdo).
    pub fn render_pill_notice(&self, pix: &mut PixmapMut, label: &str, scale: f32) {
        self.render_pill_message(pix, label, scale, &self.theme.notice, false);
    }

    /// Aviso informativo (um resultado curto, como a contagem): um círculo com "i" e o texto,
    /// montado pelo chamador só com números e frases fixas.
    pub fn render_pill_info(&self, pix: &mut PixmapMut, label: &str, scale: f32) {
        self.render_pill_message(pix, label, scale, &self.theme.info, true);
    }

    fn render_pill_message(
        &self,
        pix: &mut PixmapMut,
        label: &str,
        scale: f32,
        tokens: &MessageTokens,
        info: bool,
    ) {
        pix.fill(Color::TRANSPARENT);
        let scale = pill_scale(scale);
        self.pill_background(pix, tokens.fill, scale);
        let x0 = self.pill_strip() * scale;
        let cx = x0 + (PILL_PAD + PILL_SPIN_RADIUS) * scale;
        let cy = pix.height() as f32 / 2.0;
        let mut paint = Paint::default();
        let accent = tokens.accent;
        paint.set_color_rgba8(accent.r, accent.g, accent.b, accent.a);
        if let Some(circle) = PathBuilder::from_circle(cx, cy, PILL_SPIN_RADIUS * scale) {
            pix.fill_path(
                &circle,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        // O glifo na cor do fundo, um traço e um ponto: "!" (ponto embaixo) ou "i" (em cima).
        let bg = tokens.fill;
        paint.set_color_rgba8(bg.r, bg.g, bg.b, 255);
        let st = Stroke {
            width: 2.2 * scale,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        let (bar_from, bar_to, dot) = if info {
            (-1.0, 4.5, -4.5)
        } else {
            (-4.5, 1.0, 4.5)
        };
        let mut bar = PathBuilder::new();
        bar.move_to(cx, cy + bar_from * scale);
        bar.line_to(cx, cy + bar_to * scale);
        if let Some(bar) = bar.finish() {
            pix.stroke_path(&bar, &paint, &st, Transform::identity(), None);
        }
        if let Some(dot) = PathBuilder::from_circle(cx, cy + dot * scale, 1.3 * scale) {
            pix.fill_path(&dot, &paint, FillRule::Winding, Transform::identity(), None);
        }
        let x = x0 + (PILL_PAD + 2.0 * PILL_SPIN_RADIUS + PILL_GAP) * scale;
        self.pill_label(pix, label, x, tokens.text, scale);
    }

    /// Resultado do conta-gotas, do tamanho do aviso: as cores do aviso informativo, com uma
    /// amostra circular da cor `rgb` no lugar do "i", contornada por um anel na cor do texto para
    /// uma cor parecida com o fundo não sumir.
    pub fn render_pill_color(&self, pix: &mut PixmapMut, label: &str, rgb: [u8; 3], scale: f32) {
        pix.fill(Color::TRANSPARENT);
        let scale = pill_scale(scale);
        let tokens = &self.theme.info;
        self.pill_background(pix, tokens.fill, scale);
        let x0 = self.pill_strip() * scale;
        let cx = x0 + (PILL_PAD + PILL_SPIN_RADIUS) * scale;
        let cy = pix.height() as f32 / 2.0;
        let mut paint = Paint::default();
        let ring = tokens.text;
        paint.set_color_rgba8(ring.r, ring.g, ring.b, 255);
        if let Some(circle) = PathBuilder::from_circle(cx, cy, PILL_SPIN_RADIUS * scale) {
            pix.fill_path(
                &circle,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        paint.set_color_rgba8(rgb[0], rgb[1], rgb[2], 255);
        if let Some(swatch) =
            PathBuilder::from_circle(cx, cy, (PILL_SPIN_RADIUS - PILL_SWATCH_RING) * scale)
        {
            pix.fill_path(
                &swatch,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let x = x0 + (PILL_PAD + 2.0 * PILL_SPIN_RADIUS + PILL_GAP) * scale;
        self.pill_label(pix, label, x, tokens.text, scale);
    }

    /// Pílula de gravação (o ditado ouvindo), do tamanho de [`Skin::pill_recording_size`]:
    /// barras que sobem e descem como um medidor de áudio, sem texto, no estilo da versão
    /// (barras, blocos em degraus, pontos que pulam ou onda fina). Sem `level` (ou com um
    /// inválido), as alturas são uma animação de espera periódica em `phase` (ciclos); com ele,
    /// seguem o nível (0..=1). Animada pelos mesmos quadros da pílula comum, sem timer próprio.
    pub fn render_pill_recording(
        &self,
        pix: &mut PixmapMut,
        scale: f32,
        phase: f32,
        level: Option<f32>,
    ) {
        self.render_recording(pix, None, scale, phase, level);
    }

    /// Pílula da gravação confirmada, com o aviso legível ao lado do medidor.
    pub fn render_pill_recording_status(
        &self,
        pix: &mut PixmapMut,
        label: &str,
        scale: f32,
        phase: f32,
        level: Option<f32>,
    ) {
        self.render_recording(pix, Some(label), scale, phase, level);
    }

    fn render_recording(
        &self,
        pix: &mut PixmapMut,
        label: Option<&str>,
        scale: f32,
        phase: f32,
        level: Option<f32>,
    ) {
        pix.fill(Color::TRANSPARENT);
        let scale = pill_scale(scale);
        let tokens = &self.theme.recording;
        let (w, h) = (pix.width() as f32, pix.height() as f32);
        self.pill_background(pix, tokens.fill, scale);
        let phase = phase_fract(phase);
        let style = self.ambient.bars;
        let total = ambient::bars_width(style) * scale;
        let x0 = if label.is_some() {
            (self.pill_strip() + PILL_PAD) * scale
        } else {
            (w - total) / 2.0 + self.pill_strip() * scale / 2.0
        };
        let cy = h / 2.0;
        let max_h = (PILL_HEIGHT - 14.0) * scale;
        let level = level.filter(|v| v.is_finite());
        ambient::draw_bars(pix, style, x0, cy, scale, max_h, tokens.bars, |i, n| {
            let k = i as f32;
            let mid = (n.max(2) - 1) as f32 / 2.0;
            // Envelope: as barras do meio vão mais alto, como numa voz.
            let envelope = 1.0 - 0.55 * ((k - mid) / mid).abs();
            let wave = 0.5
                + 0.3 * ((phase * 2.0 + k * 0.17) * TAU).sin()
                + 0.2 * ((phase * 3.0 + k * 0.41) * TAU).sin();
            let amplitude = level.map_or(wave.clamp(0.0, 1.0), |v| {
                v.clamp(0.0, 1.0) * (0.55 + 0.45 * wave.clamp(0.0, 1.0))
            });
            envelope * amplitude
        });
        if let Some(label) = label {
            let x = x0 + total + PILL_GAP * scale;
            self.pill_label(pix, label, x, tokens.bars, scale);
        }
    }
}

/// Seta de voltar (para a esquerda) com centro em `(cx, cy)` e escala `s`.
fn draw_arrow(pix: &mut PixmapMut, cx: f32, cy: f32, s: f32, paint: &Paint, transform: Transform) {
    let st = Stroke {
        width: 3.0 * s,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let mut arrow = PathBuilder::new();
    arrow.move_to(cx + 11.0 * s, cy);
    arrow.line_to(cx - 11.0 * s, cy);
    arrow.move_to(cx - 2.0 * s, cy - 9.0 * s);
    arrow.line_to(cx - 11.0 * s, cy);
    arrow.line_to(cx - 2.0 * s, cy + 9.0 * s);
    if let Some(arrow) = arrow.finish() {
        pix.stroke_path(&arrow, paint, &st, transform, None);
    }
}

/// Losango (e outros polígonos) dentro de um `PathBuilder` em construção.
pub(crate) trait PushPolygon {
    fn push_polygon(&mut self, points: &[(f32, f32)]);
}

impl PushPolygon for PathBuilder {
    fn push_polygon(&mut self, points: &[(f32, f32)]) {
        for (i, &(x, y)) in points.iter().enumerate() {
            if i == 0 {
                self.move_to(x, y);
            } else {
                self.line_to(x, y);
            }
        }
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{builtin_catalog, layout};
    use tiny_skia::Pixmap;
    use toolbox_core::theme::{BarsStyle, FocusMotion, LoopMotion, PillMotion, SelectMotion};

    #[test]
    fn pilula_confirmada_desenha_o_aviso_ao_lado_do_medidor() {
        for scale in [1.0_f32, 2.0] {
            let skin = Skin::toolbox();
            let label = "Pode falar";
            let (w, h) = skin.pill_recording_status_size(label);
            let mut status = Pixmap::new(
                (w as f32 * scale).ceil() as u32,
                (h as f32 * scale).ceil() as u32,
            )
            .unwrap();
            skin.render_pill_recording_status(&mut status.as_mut(), label, scale, 0.25, Some(0.5));
            let bars = skin.theme().recording.bars;
            let first_label_x = (skin.pill_recording_size().0 as f32 * scale) as usize;
            let text_pixels = status
                .pixels()
                .chunks_exact(status.width() as usize)
                .flat_map(|row| row.iter().skip(first_label_x))
                .filter(|pixel| {
                    pixel.red() == bars.r && pixel.green() == bars.g && pixel.blue() == bars.b
                })
                .count();
            assert!(
                text_pixels > 20,
                "o aviso deve ter glifos após as barras na escala {scale}"
            );
        }
    }

    #[test]
    fn own_glyph_uses_prepared_focus_color_and_cache_keeps_colors_distinct() {
        let skin = skin("toolbox");
        let normal_color = Rgba::new(255, 0, 0, 255);
        let focus_color = Rgba::new(0, 255, 0, 255);
        let normal =
            RadialIcon::glyph("copiar", &Theme::toolbox().icons, 32, normal_color).unwrap();
        let repeated =
            RadialIcon::glyph("copiar", &Theme::toolbox().icons, 32, normal_color).unwrap();
        assert!(std::sync::Arc::ptr_eq(&normal, &repeated));
        let focus = RadialIcon::glyph("copiar", &Theme::toolbox().icons, 32, focus_color).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&normal, &focus));
        let mut changed = Theme::toolbox();
        changed.icons.stroke_width = 4.0;
        let changed_icon = RadialIcon::glyph("copiar", &changed.icons, 32, normal_color).unwrap();
        assert_ne!(normal.rgba(), changed_icon.rgba());
        let icon = RadialIcon::with_focus(normal, focus);
        for focused in [false, true] {
            let mut pix = Pixmap::new(32, 32).unwrap();
            skin.draw_item_icon(
                &mut pix.as_mut(),
                &icon,
                0,
                focused,
                (16., 16.),
                1.,
                Transform::identity(),
                None,
            );
            let expected = if focused { focus_color } else { normal_color };
            assert!(pix.pixels().iter().any(|p| p.alpha() > 0));
            for pixel in pix.pixels().iter().filter(|p| p.alpha() > 0) {
                let color = pixel.demultiply();
                assert_eq!(
                    (color.red(), color.green(), color.blue()),
                    (expected.r, expected.g, expected.b)
                );
            }
        }
    }

    const LABELS: [&str; 8] = [
        "Ditado",
        "Copiar",
        "Colar",
        "Histórico",
        "Texto IA",
        "Texto",
        "Imagens",
        "Apps",
    ];

    fn skin(name: &str) -> Skin {
        Skin::new(builtin_catalog().resolve(name).expect(name))
    }

    fn builtin_names() -> Vec<String> {
        builtin_catalog()
            .names()
            .map(|(n, _)| n.to_owned())
            .collect()
    }

    /// Menu de 8 itens parado (abertura terminada), escala 1.
    fn settled(
        skin: &Skin,
        hovered: Option<usize>,
        back: Option<bool>,
        icons: &[Option<&RadialIcon>],
    ) -> Pixmap {
        frame(skin, hovered, back, icons, skin.open_animation_ms(8) + 1.0)
    }

    fn frame(
        skin: &Skin,
        hovered: Option<usize>,
        back: Option<bool>,
        icons: &[Option<&RadialIcon>],
        elapsed: f32,
    ) -> Pixmap {
        let l = layout(8, 1.0);
        let mut p = Pixmap::new(392, 392).expect("pixmap");
        skin.render_menu(&mut p.as_mut(), &l, &LABELS, icons, hovered, back, elapsed);
        p
    }

    /// Centro do item `i` de 8, na escala 1.
    fn item_at(i: usize) -> (f32, f32) {
        let a = i as f32 * TAU / 8.0 - FRAC_PI_2;
        (196.0 + ITEM_RADIUS * a.cos(), 196.0 + ITEM_RADIUS * a.sin())
    }

    fn rgb(p: &Pixmap, x: f32, y: f32) -> [u8; 3] {
        let c = p
            .pixel(x.round() as u32, y.round() as u32)
            .expect("dentro")
            .demultiply();
        [c.red(), c.green(), c.blue()]
    }

    fn close(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 3)
    }

    #[test]
    fn cada_tema_pinta_o_item_em_foco_e_o_de_repouso_com_as_cores_do_tema() {
        for name in builtin_names().iter().filter(|n| *n != "toolbox") {
            let skin = skin(name);
            let t = skin.theme();
            let p = settled(&skin, Some(1), None, &[]);
            // Ponto 30% acima do centro do item: dentro de qualquer forma, longe do rótulo.
            let (x, y) = item_at(1);
            let size = t.item.size * t.item_focus.scale;
            let probe = if t.label.position == LabelPosition::Inside {
                y - size / 2.0 + 3.0
            } else {
                y + t.item_focus.lift - size * 0.3
            };
            let want = t.item_focus.fill.get(1).copied().expect("cor");
            assert!(
                close(rgb(&p, x, probe), want.rgb()),
                "{name}: foco {:?} ≠ {want}",
                rgb(&p, x, probe)
            );
            // Item 5 em repouso: a cor de repouso, se opaca.
            let rest = t.item.fill.get(5).copied().expect("cor");
            if rest.a == 255 && t.item.shape.get(5) != Some(&ItemShape::None) {
                let (x, y) = item_at(5);
                let got = rgb(&p, x, y - t.item.size * 0.3);
                assert!(close(got, rest.rgb()), "{name}: repouso {got:?} ≠ {rest}");
            }
            // Outro item em foco muda o desenho.
            assert_ne!(
                p.data(),
                settled(&skin, Some(2), None, &[]).data(),
                "{name}"
            );
        }
    }

    /// Pixels de `p` na caixa de lado `side` em volta de `(x, y)`.
    fn region(p: &Pixmap, (x, y): (f32, f32), side: f32) -> Vec<u8> {
        let mut out = Vec::new();
        let h = (side / 2.0) as i64;
        for dy in -h..=h {
            for dx in -h..=h {
                let px = p.pixel((x as i64 + dx) as u32, (y as i64 + dy) as u32);
                out.extend(px.map_or([0; 4], |c| [c.red(), c.green(), c.blue(), c.alpha()]));
            }
        }
        out
    }

    fn pixel_look() -> std::sync::Arc<ItemLook> {
        std::sync::Arc::new(ItemLook::new(
            builtin_catalog().resolve("pixel").expect("pixel"),
        ))
    }

    #[test]
    fn pilula_com_tema_proprio_tem_a_cor_e_a_forma_do_tema_dela_e_os_vizinhos_nao_mudam() {
        let comando = skin("comando");
        let pixel = builtin_catalog().resolve("pixel").expect("pixel");
        let mut own = skin("comando");
        own.set_item_looks(&[None, None, None, Some(pixel_look())]);
        let before = settled(&comando, Some(1), None, &[]);
        let after = settled(&own, Some(1), None, &[]);
        let size = comando.theme().item.size;
        let (x, y) = item_at(3);
        let want = pixel.item.fill.get(3).copied().expect("cor");
        let got = rgb(&after, x, y - size * 0.3);
        assert!(close(got, want.rgb()), "cor {got:?} ≠ {want}");
        let theirs = comando.theme().item.fill.get(3).copied().expect("cor");
        assert!(
            !close(want.rgb(), theirs.rgb()),
            "o teste precisa de cores distintas"
        );
        // A forma (e a borda) vêm do pixel: só a cor do pixel no comando sai diferente.
        let mut painted = skin("comando");
        let mut highlights = vec![Highlight::default(); 8];
        highlights[3].color = Some(want);
        painted.set_highlights(&highlights);
        let painted = settled(&painted, Some(1), None, &[]);
        assert_ne!(
            region(&after, (x, y), size + 8.0),
            region(&painted, (x, y), size + 8.0)
        );
        // Os vizinhos, o item em foco e o centro continuam iguais.
        for i in [1, 5, 7] {
            let at = item_at(i);
            assert_eq!(
                region(&before, at, size * 0.8),
                region(&after, at, size * 0.8),
                "item {i}"
            );
        }
        assert_eq!(
            region(&before, (196.0, 196.0), 40.0),
            region(&after, (196.0, 196.0), 40.0)
        );
    }

    #[test]
    fn foco_na_pilula_com_tema_proprio_usa_o_foco_do_tema_dela() {
        let pixel = builtin_catalog().resolve("pixel").expect("pixel");
        let mut own = skin("comando");
        own.set_item_looks(&[None, Some(pixel_look())]);
        let p = settled(&own, Some(1), None, &[]);
        let size = own.theme().item.size * pixel.item_focus.scale;
        let (x, y) = item_at(1);
        let want = pixel.item_focus.fill.get(1).copied().expect("cor");
        let got = rgb(&p, x, y + pixel.item_focus.lift - size * 0.3);
        assert!(close(got, want.rgb()), "foco {got:?} ≠ {want}");
        let comando = own.theme().item_focus.fill.get(1).copied().expect("cor");
        assert!(
            !close(want.rgb(), comando.rgb()),
            "o teste precisa de cores distintas"
        );
    }

    #[test]
    fn sem_tema_por_item_o_menu_sai_igual() {
        for name in ["comando", "toolbox", "bauhaus", "memphis"] {
            let plain = skin(name);
            let mut emptied = skin(name);
            emptied.set_item_looks(&[None, None]);
            let mut back = skin(name);
            back.set_item_looks(&[None, Some(pixel_look())]);
            let _ = settled(&back, Some(1), None, &[]);
            back.set_item_looks(&[]);
            for hovered in [None, Some(1)] {
                let want = settled(&plain, hovered, None, &[]);
                assert_eq!(
                    want.data(),
                    settled(&emptied, hovered, None, &[]).data(),
                    "{name}"
                );
                assert_eq!(
                    want.data(),
                    settled(&back, hovered, None, &[]).data(),
                    "{name}"
                );
                let mid = frame(&plain, hovered, None, &[], plain.open_animation_ms(8) * 0.5);
                let got = frame(
                    &emptied,
                    hovered,
                    None,
                    &[],
                    plain.open_animation_ms(8) * 0.5,
                );
                assert_eq!(mid.data(), got.data(), "{name} na abertura");
            }
        }
    }

    #[test]
    fn bauhaus_alterna_circulo_quadrado_arco_e_arco_deitado() {
        let skin = skin("bauhaus");
        let p = settled(&skin, None, None, &[]);
        let fill = |i: usize| skin.theme().item.fill.get(i).copied().expect("cor").rgb();
        let half = 62.0 / 2.0 - 3.0;
        let corner = |i: usize, sx: f32, sy: f32| {
            let (x, y) = item_at(i);
            close(rgb(&p, x + sx * half, y + sy * half), fill(i))
        };
        // 0: círculo (cantos vazios); 1: quadrado (cantos cheios).
        assert!(!corner(0, -1.0, -1.0) && !corner(0, 1.0, 1.0));
        assert!(corner(1, -1.0, -1.0) && corner(1, 1.0, 1.0));
        // 2: arco (redondo em cima, reto embaixo).
        assert!(!corner(2, -1.0, -1.0) && corner(2, -1.0, 1.0) && corner(2, 1.0, 1.0));
        // 3: "D" deitado (reto à esquerda, redondo à direita).
        assert!(corner(3, -1.0, -1.0) && corner(3, -1.0, 1.0));
        assert!(!corner(3, 1.0, -1.0) && !corner(3, 1.0, 1.0));
        // A cruz preta passa entre os itens.
        assert!(close(rgb(&p, 196.0, 196.0 - 60.0), [0x14; 3]));
    }

    #[test]
    fn memphis_pinta_o_icone_em_foco_com_a_cor_do_item() {
        let skin = skin("memphis");
        let px = skin.icon_px(&layout(8, 1.0));
        let white = RadialIcon::new(px, px, [255; 4].repeat((px * px) as usize)).expect("ícone");
        let icons = vec![Some(&white); 8];
        let p = settled(&skin, Some(1), None, &icons);
        let (x, y) = item_at(1);
        assert!(
            close(rgb(&p, x, y), [0x00, 0xc2, 0xa8]),
            "{:?}",
            rgb(&p, x, y)
        );
        let (x, y) = item_at(2);
        assert!(close(rgb(&p, x, y), [0x1b; 3]), "{:?}", rgb(&p, x, y));
        // A sombra deslocada também leva a cor do item.
        // (Embaixo do item, no trecho que só a sombra de 6 px cobre.)
        let (x, y) = item_at(1);
        assert!(close(
            rgb(&p, x + 6.0, y + 62.0 / 2.0 + 3.0),
            [0x00, 0xc2, 0xa8]
        ));
    }

    #[test]
    fn tema_que_tinge_mantem_as_cores_do_icone_de_app() {
        let skin = skin("memphis");
        let px = skin.icon_px(&layout(8, 1.0));
        // Ícone de app típico: fundo opaco colorido com um desenho de outra cor no meio.
        let middle = px / 4..px - px / 4;
        let app: Vec<u8> = (0..px * px)
            .flat_map(|i| {
                if middle.contains(&(i % px)) && middle.contains(&(i / px)) {
                    [255, 255, 255, 255]
                } else {
                    [200, 30, 30, 255]
                }
            })
            .collect();
        let app = RadialIcon::new(px, px, app).expect("ícone");
        let icons = vec![Some(&app); 8];
        let p = settled(&skin, Some(1), None, &icons);
        for index in [1, 2] {
            let (x, y) = item_at(index);
            let (center, edge) = (rgb(&p, x, y), rgb(&p, x - px as f32 * 0.4, y));
            assert!(close(center, [255; 3]), "item {index}: {center:?}");
            assert!(close(edge, [200, 30, 30]), "item {index}: {edge:?}");
        }
    }

    #[test]
    fn cyberpunk_tem_dois_aneis_tracejados_e_o_setor_em_foco_entre_eles() {
        let skin = skin("cyberpunk");
        let t = skin.theme();
        let p = settled(&skin, None, None, &[]);
        // Traço fino com antisserrilhado: conta o ponto pelo matiz (amarelo ou ciano), não pela
        // cor exata.
        let yellow = |c: [u8; 3]| c[0] > 90 && c[1] > 90 && c[2] < 60;
        let cyan = |c: [u8; 3]| c[1] > 60 && c[2] > 60 && c[0] < 40;
        let along = |r: f32, hue: &dyn Fn([u8; 3]) -> bool| {
            (0..720)
                .map(|k| k as f32 * TAU / 720.0)
                .filter(|a| hue(rgb(&p, 196.0 + r * a.cos(), 196.0 + r * a.sin())))
                .count()
        };
        let outer = along(ITEM_RADIUS + t.ring.offset, &yellow);
        let inner = along(ITEM_RADIUS - t.ring.offset, &cyan);
        // Tracejados: parte da volta com traço, parte sem; o pontilhado interno ([2, 6]) cobre
        // bem menos que o traço-ponto externo ([40, 8, 4, 8]).
        assert!(outer > 150 && outer < 700, "externo {outer} de 720");
        assert!(inner > 60 && inner < outer / 2, "interno {inner} de 720");
        // Setor em foco: amarelo translúcido fora do item, dentro do setor.
        let a = 2.0 * TAU / 8.0 - FRAC_PI_2 + 18f32.to_radians();
        let (x, y) = (196.0 + ITEM_RADIUS * a.cos(), 196.0 + ITEM_RADIUS * a.sin());
        let lit = settled(&skin, Some(2), None, &[]);
        let (off, on) = (rgb(&p, x, y), rgb(&lit, x, y));
        assert!(
            on[0] > off[0] + 10 && on[1] > off[1] + 10 && on[2] <= off[2] + 3,
            "{off:?} → {on:?}"
        );
    }

    #[test]
    fn pontos_do_pixel_painel_do_bege_e_disco_do_blocos() {
        let skin = skin("pixel");
        let p = settled(&skin, None, None, &[]);
        let a = 20f32.to_radians() - FRAC_PI_2;
        let dot = rgb(
            &p,
            196.0 + ITEM_RADIUS * a.cos(),
            196.0 + ITEM_RADIUS * a.sin(),
        );
        assert!(close(dot, skin.theme().ring.color.rgb()), "{dot:?}");

        let bege = self::skin("bege");
        let t = bege.theme();
        let p = settled(&bege, None, None, &[]);
        let half = bege.plate_half();
        // Contorno do painel (2 px) à esquerda; relevo na base; superfície no meio.
        assert!(close(
            rgb(&p, 196.0 - half + 1.0, 196.0),
            t.ring.border.rgb()
        ));
        assert!(close(
            rgb(&p, 196.0, 196.0 + half - 5.0),
            t.ring.shade.rgb()
        ));
        assert!(close(rgb(&p, 196.0, 196.0), t.ring.color.rgb()));

        let blocos = self::skin("blocos");
        let p = settled(&blocos, None, None, &[]);
        let half = blocos.plate_half();
        let mid = rgb(&p, 196.0, 196.0);
        let base = rgb(&p, 196.0, 196.0 + half - 3.0);
        assert!(close(mid, blocos.theme().ring.color.rgb()));
        assert!(
            base.iter().zip(mid).all(|(b, m)| *b + 10 < m),
            "{base:?} vs {mid:?}"
        );
    }

    fn with_backdrop(name: &str, mode: BackdropMode) -> Skin {
        let mut s = skin(name);
        s.set_backdrop(mode, VariantLetter::A);
        s
    }

    fn alpha_at(p: &Pixmap, x: f32, y: f32) -> u8 {
        p.pixel(x.round() as u32, y.round() as u32)
            .map_or(0, |c| c.alpha())
    }

    #[test]
    fn prato_do_anel_so_aparece_no_modo_disco() {
        // A meio caminho entre os itens 0 e 1, no círculo dos itens.
        let (a0, a1) = (-FRAC_PI_2, TAU / 8.0 - FRAC_PI_2);
        let gap = (
            196.0 + ITEM_RADIUS * (a0.cos() + a1.cos()) / 2.0,
            196.0 + ITEM_RADIUS * (a0.sin() + a1.sin()) / 2.0,
        );
        for name in ["bege", "blocos"] {
            let disco = settled(&with_backdrop(name, BackdropMode::Disco), None, None, &[]);
            assert!(
                alpha_at(&disco, 196.0, 196.0) > 0,
                "{name}: o disco tem o prato"
            );
            for mode in [BackdropMode::Anel, BackdropMode::Pilulas] {
                let s = with_backdrop(name, mode);
                let what = format!("{name} {mode:?}");
                // Parado (camadas guardadas), com e sem foco, e no fim da abertura.
                let open = s.open_animation_ms(8);
                for (p, quando) in [
                    (settled(&s, None, None, &[]), "parado"),
                    (settled(&s, Some(2), None, &[]), "com foco"),
                    (frame(&s, None, None, &[], open * 0.9), "abrindo"),
                ] {
                    assert_eq!(alpha_at(&p, 196.0, 196.0), 0, "{what} {quando}: centro");
                    assert_eq!(
                        alpha_at(&p, 196.0, 196.0 - 60.0),
                        0,
                        "{what} {quando}: dentro do anel"
                    );
                    assert_eq!(alpha_at(&p, 2.0, 2.0), 0, "{what} {quando}: canto");
                }
                let p = settled(&s, None, None, &[]);
                if mode == BackdropMode::Anel {
                    assert!(alpha_at(&p, gap.0, gap.1) > 0, "{what}: a faixa continua");
                } else {
                    assert_eq!(alpha_at(&p, gap.0, gap.1), 0, "{what}: entre dois itens");
                }
            }
        }
    }

    /// Onde `p` tem algo, crescido `r` px em cada direção (em quadrado). A dilatação é
    /// separável: primeiro nas linhas, depois nas colunas, cada uma por somas de prefixo.
    fn grown_mask(p: &Pixmap, r: i64) -> Vec<bool> {
        let (w, h) = (p.width() as usize, p.height() as usize);
        let r = r.max(0) as usize;
        // Em `line` (comprimento `len`, passo `stride` a partir de `start`), marca o que
        // tem algo a até `r` posições.
        let dilate = |src: &[bool], len: usize, at: &dyn Fn(usize) -> usize| -> Vec<bool> {
            let mut prefix = vec![0usize; len + 1];
            for i in 0..len {
                prefix[i + 1] = prefix[i] + usize::from(src[at(i)]);
            }
            (0..len)
                .map(|i| prefix[(i + r + 1).min(len)] > prefix[i.saturating_sub(r)])
                .collect()
        };
        let solid: Vec<bool> = p.pixels().iter().map(|c| c.alpha() > 0).collect();
        let mut rows = vec![false; w * h];
        for y in 0..h {
            let line = dilate(&solid, w, &|x| y * w + x);
            rows[y * w..(y + 1) * w].copy_from_slice(&line);
        }
        let mut out = vec![false; w * h];
        for x in 0..w {
            let line = dilate(&rows, h, &|y| y * w + x);
            for (y, v) in line.into_iter().enumerate() {
                out[y * w + x] = v;
            }
        }
        out
    }

    #[test]
    fn sombra_das_pilulas_acompanha_cada_pilula_na_animacao() {
        // No meio da abertura, cada pílula está num lugar (e num tamanho) só dela.
        for name in builtin_names() {
            let s = with_backdrop(&name, BackdropMode::Pilulas);
            // Sem pílula visível (só o texto, como no Fósforo, ou forma sem cor, como no
            // Noturno), não há onde conferir a sombra.
            let item = &s.theme().item;
            let clear = |c: Option<&Rgba>| c.is_none_or(|c| c.is_transparent());
            let shapeless = item.shape.get(0) == Some(&ItemShape::None)
                || (clear(item.fill.get(0)) && clear(item.border.get(0)));
            if s.classic() || shapeless {
                continue;
            }
            let mut bare = with_backdrop(&name, BackdropMode::Pilulas);
            bare.set_backdrop_apart(true);
            let open = s.open_animation_ms(8);
            for k in [0.2, 0.4, 0.6] {
                let full = frame(&s, None, None, &[], open * k);
                let base = frame(&bare, None, None, &[], open * k);
                // O que a sombra muda fica colado nas pílulas de agora: a camada mais larga
                // passa 5,5 px da pílula, com 3 px de queda.
                let near = grown_mask(&base, 10);
                for (i, (f, b)) in full.pixels().iter().zip(base.pixels()).enumerate() {
                    if f != b {
                        let (x, y) = (i % 392, i / 392);
                        assert!(
                            near[i],
                            "{name} {k}: sombra longe das pílulas em ({x}, {y})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn sombra_da_pilula_em_foco_fica_guardada_e_sai_igual() {
        use BackdropMode::{Anel, Pilulas};
        use VariantLetter::{A, B, D};
        for (name, mode, letter) in [
            ("jellykit", Pilulas, A),
            ("comando", Anel, B),
            ("blocos", Pilulas, D),
        ] {
            let mut s = skin(name);
            s.set_backdrop(mode, letter);
            assert!(s.shadows_on_items(), "{name} {mode:?} {letter}");
            let key = |s: &Skin| {
                let scratch = s.scratch.borrow();
                scratch.still.as_ref().and_then(|l| l.focus_shadow_key)
            };
            // O 1º quadro com o foco vai direto; o 2º, igual, monta a camada; o 3º só compõe.
            let first = settled(&s, Some(2), None, &[]);
            assert_eq!(key(&s), None, "{name}: camada no 1º quadro");
            // Direto sobre o fundo ou composta da camada: o mesmo desenho, a menos do
            // arredondamento nas bordas (até 2 níveis, num quadro só).
            let second = settled(&s, Some(2), None, &[]);
            let worst = first
                .data()
                .iter()
                .zip(second.data())
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(worst.is_some_and(|d| d <= 2), "{name}: 1º × 2º {worst:?}");
            let kept = key(&s);
            assert!(kept.is_some_and(|(i, _)| i == 2), "{name}: nada guardado");
            let third = settled(&s, Some(2), None, &[]);
            assert_eq!(third.data(), second.data());
            assert_eq!(key(&s), kept);
            // Outro foco: direto primeiro, a camada antiga fica; voltar dá o mesmo quadro.
            assert_ne!(settled(&s, Some(5), None, &[]).data(), first.data());
            assert_eq!(key(&s), kept);
            assert_ne!(settled(&s, Some(5), None, &[]).data(), first.data());
            assert!(key(&s).is_some_and(|(i, _)| i == 5));
            assert_eq!(settled(&s, Some(2), None, &[]).data(), first.data());
            assert_eq!(settled(&s, Some(2), None, &[]).data(), second.data());
            // Sem foco, nada da camada aparece.
            let mut bare = skin(name);
            bare.set_backdrop(mode, letter);
            assert_eq!(
                settled(&s, None, None, &[]).data(),
                settled(&bare, None, None, &[]).data()
            );
        }
    }

    #[test]
    fn enfeite_de_cada_pilula_acompanha_a_pilula_na_animacao() {
        // Halo, tecla, selo, gota, adesivo, forma: tudo o que é de uma pílula vai com ela. No
        // meio da abertura, as pílulas ainda não chegaram ao lugar de repouso; um enfeite
        // parado no fundo ficaria lá, longe delas.
        let families = crate::backdrops::FAMILIES;
        let mut checked = 0;
        for name in families {
            let probe = skin(name);
            let item = &probe.theme().item;
            let clear = |c: Option<&Rgba>| c.is_none_or(|c| c.is_transparent());
            let shapeless = item.shape.get(0) == Some(&ItemShape::None)
                || (clear(item.fill.get(0)) && clear(item.border.get(0)));
            for mode in [BackdropMode::Anel, BackdropMode::Pilulas] {
                for letter in VariantLetter::ALL {
                    let mut s = skin(name);
                    s.set_backdrop(mode, letter);
                    if s.classic() || shapeless || !s.shadows_per_item() {
                        continue;
                    }
                    let mut bare = skin(name);
                    bare.set_backdrop(mode, letter);
                    bare.set_backdrop_apart(true);
                    // O enfeite em repouso: o que um desenho parado no fundo mostraria.
                    let rest_full = settled(&s, None, None, &[]);
                    let rest_base = settled(&bare, None, None, &[]);
                    let open = s.open_animation_ms(8);
                    for k in [0.2, 0.4, 0.6] {
                        let full = frame(&s, None, None, &[], open * k);
                        let base = frame(&bare, None, None, &[], open * k);
                        // O maior enfeite (a ponta da gota do Jellykit C) passa ~45 px da
                        // pílula, mais o crescimento dela no meio da abertura.
                        let near = grown_mask(&base, 56);
                        let mut drawn = 0;
                        for (i, (f, b)) in full.pixels().iter().zip(base.pixels()).enumerate() {
                            if f != b {
                                drawn += 1;
                                let (x, y) = (i % 392, i / 392);
                                assert!(
                                    near[i],
                                    "{name} {mode:?} {letter} {k}: enfeite longe das pílulas \
                                     em ({x}, {y})"
                                );
                            }
                        }
                        assert!(drawn > 0, "{name} {mode:?} {letter} {k}: sem enfeite");
                        // O teste distingue: no começo da abertura, o enfeite está em outro
                        // lugar que em repouso (um enfeite parado no fundo estaria no mesmo).
                        // Só vale se as pílulas estão fora do lugar de repouso (no Bege, elas
                        // acendem no lugar, uma a uma).
                        let pills_moved = base
                            .pixels()
                            .iter()
                            .zip(rest_base.pixels())
                            .any(|(b, r)| b.alpha() > 0 && r.alpha() == 0);
                        if k == 0.2 && pills_moved {
                            let diff = |p: &Pixmap, q: &Pixmap| -> Vec<bool> {
                                p.pixels()
                                    .iter()
                                    .zip(q.pixels())
                                    .map(|(a, b)| a != b)
                                    .collect()
                            };
                            let now = diff(&full, &base);
                            let rest = diff(&rest_full, &rest_base);
                            let moved = now.iter().zip(&rest).filter(|(n, r)| **n && !**r).count();
                            // Na abertura que cresce no lugar (pop), o enfeite anda pouco; aí o
                            // sinal é o enfeite em repouso que sumiu: um parado continuaria lá,
                            // descoberto pela pílula ainda pequena.
                            let at_rest = rest.iter().filter(|r| **r).count();
                            let gone = now.iter().zip(&rest).filter(|(n, r)| !**n && **r).count();
                            assert!(
                                moved * 4 > drawn || gone * 4 > at_rest,
                                "{name} {mode:?} {letter}: o enfeite não saiu do lugar \
                                 ({moved} de {drawn} px novos, {gone} de {at_rest} sumidos)"
                            );
                        }
                    }
                    checked += 1;
                }
            }
        }
        // As versões por pílula, menos as do ToolBox (o tema padrão é de fatias: lá tudo fica
        // no fundo) e as do Noturno e do Fósforo (pílula sem forma, sem onde conferir).
        assert_eq!(checked, 22);
    }

    #[test]
    fn fundo_nao_esconde_nenhuma_pilula() {
        // Em toda versão de toda família, cada pílula se distingue do que está atrás dela:
        // pela cor (amostras dentro da pílula, comparadas com o fundo sozinho no mesmo
        // ponto) ou pelo contorno do tema.
        let same = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 16);
        let families = crate::backdrops::FAMILIES;
        let l = layout(8, 1.0);
        let mut problems = Vec::new();
        for name in families {
            for mode in [
                BackdropMode::Disco,
                BackdropMode::Anel,
                BackdropMode::Pilulas,
            ] {
                for letter in VariantLetter::ALL {
                    let mut s = skin(name);
                    s.set_backdrop(mode, letter);
                    if s.classic() {
                        continue;
                    }
                    let item = &s.theme().item;
                    let mut back = Pixmap::new(392, 392).expect("pixmap");
                    s.render_backdrop(&mut back.as_mut(), &l);
                    let menu = settled(&s, None, None, &[]);
                    let half = item.size / 2.0;
                    for i in 0..8 {
                        let fill = item.fill.get(i).copied().unwrap_or(Rgba::TRANSPARENT);
                        if fill.is_transparent() || item.shape.get(i) == Some(&ItemShape::None) {
                            continue;
                        }
                        let (x, y) = item_at(i);
                        let mut hidden = 0;
                        let mut outlined = 0;
                        for (dx, dy) in [
                            (-1.0, -1.0),
                            (0.0, -1.0),
                            (1.0, -1.0),
                            (-1.0, 0.0),
                            (1.0, 0.0),
                            (-1.0, 1.0),
                            (0.0, 1.0),
                            (1.0, 1.0),
                        ] {
                            let (px, py) = (x + dx * half * 0.5, y + dy * half * 0.5);
                            if alpha_at(&back, px, py) < 200 {
                                continue;
                            }
                            let behind = rgb(&back, px, py);
                            if same(rgb(&menu, px, py), behind) {
                                hidden += 1;
                                let border = item.border.get(i).copied();
                                if item.border_width > 0.0
                                    && border.is_some_and(|b| {
                                        !b.is_transparent() && !same(b.rgb(), behind)
                                    })
                                {
                                    outlined += 1;
                                }
                            }
                        }
                        if hidden >= 3 && outlined < hidden {
                            problems.push(format!(
                                "{name} {mode:?} {letter}: pílula {i} some no fundo \
                                 ({hidden} de 8 pontos)"
                            ));
                        }
                    }
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn sombra_das_pilulas_cresce_com_o_foco() {
        let s = with_backdrop("bauhaus", BackdropMode::Pilulas);
        let t = s.theme();
        let grow = t.item_focus.scale;
        assert!(grow > 1.1, "o teste precisa de um foco que cresce");
        let rest_half = t.item.size / 2.0;
        let focus_half = rest_half * grow;
        let lift = t.item_focus.lift;
        let (x, y) = item_at(0);
        // Parado e sem foco (camadas guardadas): a sombra do repouso, à esquerda do item 0.
        let still = settled(&s, None, None, &[]);
        assert!(
            alpha_at(&still, x - rest_half - 2.0, y + 3.0) > 0,
            "sombra parada"
        );
        assert_eq!(
            alpha_at(&still, x - focus_half - 4.0, y + 3.0),
            0,
            "sem foco, a sombra não chega lá"
        );
        // Em foco, ela acompanha a pílula maior (e a subida dela).
        let focused = settled(&s, Some(0), None, &[]);
        assert!(
            alpha_at(&focused, x - focus_half - 4.0, y + lift + 3.0) > 0,
            "a sombra cresce com o foco"
        );
        assert_eq!(
            alpha_at(&focused, x - focus_half - 12.0, y + lift + 3.0),
            0,
            "mas não passa da camada mais larga"
        );
    }

    #[test]
    fn comando_numera_os_itens_em_selos_com_a_fonte_propria() {
        let skin = skin("comando");
        assert_eq!(
            skin.badge.as_ref().map(Face::family),
            Some("JetBrains Mono")
        );
        assert_eq!(skin.label.as_ref().map(Face::family), Some("Inter"));
        let p = settled(&skin, None, None, &[]);
        let (x, y) = item_at(0);
        let size = skin.theme().item.size;
        let (bx, by) = (x + size * 0.39, y - size * 0.39);
        // Canto do selo com a cor dele; o número claro no meio.
        assert!(close(
            rgb(&p, bx - 8.0, by - 8.0),
            skin.theme().item.badge.fill.rgb()
        ));
        let bright = (-5..=5)
            .flat_map(|dx| (-6..=6).map(move |dy| (dx, dy)))
            .filter(|(dx, dy)| rgb(&p, bx + *dx as f32, by + *dy as f32)[0] > 150)
            .count();
        assert!(bright > 4, "{bright}");
        // Sem selo no tema padrão.
        assert!(!Skin::toolbox().theme().item.badge.show);
    }

    #[test]
    fn fontes_do_tema_no_menu_nas_pilulas_e_na_janela() {
        for name in builtin_names() {
            let skin = skin(&name);
            let t = skin.theme();
            let family = |f: &Option<String>| f.clone().unwrap_or_else(|| t.font.family.clone());
            assert_eq!(
                skin.base.as_ref().map(Face::family),
                Some(t.font.family.as_str()),
                "{name}"
            );
            assert_eq!(
                skin.label.as_ref().map(Face::family),
                Some(family(&t.label.font).as_str()),
                "{name}"
            );
            assert_eq!(
                skin.pill.as_ref().map(Face::family),
                Some(family(&t.pill.font).as_str()),
                "{name}"
            );
        }
        // A janela mede e desenha com a fonte do tema, não com a padrão.
        let jost = skin("bauhaus");
        let fira = Skin::toolbox();
        let text = "Área de transferência";
        assert_ne!(
            jost.window_text_width(text, 14.0),
            fira.window_text_width(text, 14.0)
        );
        assert_eq!(
            fira.window_text_width(text, 14.0),
            crate::text_width_px(text, 14.0)
        );
        let draw = |s: &Skin| {
            let mut p = Pixmap::new(220, 30).expect("pixmap");
            s.window_text(&mut p.as_mut(), text, 2.0, 20.0, 14.0, [255; 3], 1.0, 200.0);
            p
        };
        assert_ne!(draw(&jost).data(), draw(&fira).data());
        // Família desconhecida cai na fonte padrão, sem falhar.
        let mut odd = Theme::toolbox();
        odd.font.family = "Comic Sans".into();
        assert_eq!(
            Skin::new(odd).base.as_ref().map(Face::family),
            Some("Fira Sans")
        );
    }

    #[test]
    fn pilulas_seguem_o_tema() {
        // Cyberpunk: faixa magenta só à esquerda.
        let cyber = skin("cyberpunk");
        let (w, h) = cyber.pill_size("Corrigindo…");
        let mut p = Pixmap::new(w, h).expect("pixmap");
        cyber.render_pill(&mut p.as_mut(), "Corrigindo…", 1.0, 0.0);
        let mid = h as f32 / 2.0;
        assert!(close(rgb(&p, 1.0, mid), [0xff, 0x2a, 0x6d]));
        assert!(close(rgb(&p, w as f32 - 2.0, mid), [0x1a, 0x1a, 0x22]));
        // Bege: borda em volta toda e sem indicador (pílula parada, mais estreita).
        let bege = skin("bege");
        assert!(!bege.pill_animates() && cyber.pill_animates());
        let (w, h) = bege.pill_size("CORRIGINDO");
        let mut p = Pixmap::new(w, h).expect("pixmap");
        bege.render_pill(&mut p.as_mut(), "CORRIGINDO", 1.0, 0.0);
        let border = bege.theme().pill.border.rgb();
        assert!(close(rgb(&p, w as f32 - 1.5, h as f32 / 2.0), border));
        assert!(close(rgb(&p, 1.5, h as f32 / 2.0), border));
        let mut a = Pixmap::new(w, h).expect("pixmap");
        bege.render_pill(&mut a.as_mut(), "CORRIGINDO", 1.0, 0.5);
        assert_eq!(a.data(), p.data(), "sem indicador, a fase não muda nada");
        // Cada tema desenha as cinco pílulas no tamanho que pede, com o fundo do token.
        for name in builtin_names() {
            let skin = skin(&name);
            let t = skin.theme().clone();
            let check = |p: &Pixmap, fill: Rgba| {
                if fill.a == 255 {
                    let got = rgb(p, p.width() as f32 - 8.0, p.height() as f32 / 2.0);
                    assert!(close(got, fill.rgb()), "{name}: {got:?} ≠ {fill}");
                }
            };
            let (w, h) = skin.pill_size("Traduzindo…");
            let mut p = Pixmap::new(w, h).expect("pixmap");
            skin.render_pill(&mut p.as_mut(), "Traduzindo…", 1.0, 0.25);
            check(&p, t.pill.fill);
            let (w, h) = skin.pill_notice_size("Falhou");
            let mut p = Pixmap::new(w, h).expect("pixmap");
            skin.render_pill_notice(&mut p.as_mut(), "Falhou", 1.0);
            check(&p, t.notice.fill);
            skin.render_pill_info(&mut p.as_mut(), "Falhou", 1.0);
            check(&p, t.info.fill);
            skin.render_pill_color(&mut p.as_mut(), "Falhou", [1, 2, 3], 1.0);
            check(&p, t.info.fill);
            let (w, h) = skin.pill_recording_size();
            let mut p = Pixmap::new(w, h).expect("pixmap");
            skin.render_pill_recording(&mut p.as_mut(), 1.0, 0.3, Some(0.5));
            check(&p, t.recording.fill);
            assert!(
                p.pixels()
                    .iter()
                    .any(|c| close([c.red(), c.green(), c.blue()], t.recording.bars.rgb())),
                "{name}: barras"
            );
        }
    }

    #[test]
    fn abertura_de_cada_tema_comeca_vazia_anima_e_termina_parada() {
        for name in builtin_names() {
            let skin = skin(&name);
            let a = skin.theme().resolved_motion().expect("pacote de fábrica");
            let total = skin.open_animation_ms(8);
            assert!(total >= a.open_ms as f32, "{name}");
            assert!(
                total <= (a.open_ms + 7 * a.stagger_ms) as f32,
                "{name}: {total}"
            );
            assert!(
                frame(&skin, Some(3), Some(false), &[], 0.0)
                    .pixels()
                    .iter()
                    .all(|c| c.alpha() == 0),
                "{name}: quadro zero vazio"
            );
            let end = frame(&skin, Some(3), Some(false), &[], total);
            assert_eq!(
                end.data(),
                frame(&skin, Some(3), Some(false), &[], total + 900.0).data(),
                "{name}: parado depois do fim"
            );
            let mid = frame(&skin, Some(3), Some(false), &[], total * 0.3);
            assert_ne!(mid.data(), end.data(), "{name}: o meio difere do fim");
            assert_eq!(
                mid.data(),
                frame(&skin, Some(3), Some(false), &[], total * 0.3).data(),
                "{name}: determinístico"
            );
            // Tempo inválido não derruba.
            let _ = frame(&skin, None, None, &[], f32::NAN);
        }
    }

    #[test]
    fn digitacao_mostra_item_a_item_e_queda_vem_de_cima() {
        // Pixel: `type`; cada item acende no fim da própria janela (98% em `anim.py`), um
        // atraso depois do anterior. Logo depois do segundo, só os dois primeiros apareceram.
        // (Fora do centro do item: o ponto do anel, da mesma cor, fica embaixo dele.)
        // A digitação é a versão A; a fábrica agora usa D (sprites).
        let mut theme = builtin_catalog().resolve("pixel").expect("pixel");
        theme.motion.pack = Some(toolbox_core::theme::VariantLetter::A);
        let pixel = Skin::new(theme);
        let a = pixel.theme().resolved_motion().expect("digitação");
        let p = frame(&pixel, None, None, &[], (a.stagger_ms + a.open_ms) as f32);
        let fill = pixel.theme().item.fill.get(0).copied().expect("cor").rgb();
        let has = |i: usize| {
            let (x, y) = item_at(i);
            close(rgb(&p, x, y - 15.0), fill)
        };
        assert!(has(0) && has(1) && !has(2) && !has(7));
        // Blocos: `drop`; no começo o item 0 está acima do lugar.
        let mut theme = builtin_catalog().resolve("blocos").expect("blocos");
        theme.motion.pack = Some(toolbox_core::theme::VariantLetter::A);
        let blocos = Skin::new(theme);
        let early = frame(&blocos, None, None, &[], 60.0);
        let fill = blocos.theme().item.fill.get(0).copied().expect("cor").rgb();
        let (x, y) = item_at(0);
        let size = blocos.theme().item.size;
        assert!(!close(rgb(&early, x, y + size * 0.4), fill));
        let done = settled(&blocos, None, None, &[]);
        assert!(close(rgb(&done, x, y + size * 0.1), fill));
        // Bauhaus: `spin`; no meio da abertura a cruz ainda está girada.
        let bauhaus = skin("bauhaus");
        let turning = frame(&bauhaus, None, None, &[], 90.0);
        let still = settled(&bauhaus, None, None, &[]);
        assert_ne!(
            rgb(&turning, 196.0, 196.0 - 60.0),
            rgb(&still, 196.0, 196.0 - 60.0)
        );
    }

    #[test]
    fn formas_ficam_dentro_da_caixa() {
        let bbox = (10.0, 20.0, 60.0, 50.0);
        for shape in [
            ItemShape::Circle,
            ItemShape::Rounded,
            ItemShape::Square,
            ItemShape::Diamond,
            ItemShape::Blob,
            ItemShape::CutCorners,
            ItemShape::Pixel,
            ItemShape::Arch,
            ItemShape::ArchRight,
            ItemShape::Brick,
        ] {
            let path = shape_path(shape, bbox, 10.0, 4.0, 1).expect("forma");
            let b = path.bounds();
            assert!(
                b.left() >= 9.99 && b.top() >= 19.99 && b.right() <= 70.01 && b.bottom() <= 70.01,
                "{shape:?}: {b:?}"
            );
        }
        assert!(shape_path(ItemShape::None, bbox, 0.0, 0.0, 0).is_none());
        assert!(shape_path(ItemShape::Circle, (0.0, 0.0, 0.0, 10.0), 0.0, 0.0, 0).is_none());
    }

    #[test]
    fn icone_no_tamanho_do_tema_e_menu_vazio() {
        assert_eq!(Skin::toolbox().icon_px(&layout(8, 1.0)), 28);
        assert_eq!(skin("noturno").icon_px(&layout(8, 2.0)), 40);
        let l = layout(0, 1.0);
        let mut p = Pixmap::new(392, 392).expect("pixmap");
        skin("memphis").render_menu(&mut p.as_mut(), &l, &[], &[], None, None, 500.0);
        assert!(p.pixels().iter().all(|c| c.alpha() == 0));
    }

    /// Referência explícita da API antiga, independente do pacote de fábrica atual.
    fn legacy_skin() -> Skin {
        let mut theme = Theme::toolbox();
        theme.motion = ThemeMotion::default();
        Skin::new(theme)
    }

    #[test]
    fn tema_padrao_pelos_milissegundos_e_igual_a_fracao() {
        let skin = legacy_skin();
        let l = layout(5, 1.25);
        let side = (l.center.0 * 2.0).ceil() as u32;
        let mut a = Pixmap::new(side, side).expect("pixmap");
        let mut b = Pixmap::new(side, side).expect("pixmap");
        skin.render_menu(
            &mut a.as_mut(),
            &l,
            &LABELS[..5],
            &[],
            Some(2),
            Some(true),
            60.0,
        );
        skin.render_menu_fraction(
            &mut b.as_mut(),
            &l,
            &LABELS[..5],
            &[],
            Some(2),
            Some(true),
            0.5,
        );
        assert_eq!(a.data(), b.data());
        assert_eq!(skin.open_animation_ms(5), crate::OPEN_ANIMATION_MS as f32);
    }

    fn closing(skin: &Skin, hovered: Option<usize>, back: Option<bool>, elapsed: f32) -> Pixmap {
        let l = layout(8, 1.0);
        let mut p = Pixmap::new(392, 392).expect("pixmap");
        skin.render_menu_closing(&mut p.as_mut(), &l, &LABELS, &[], hovered, back, elapsed);
        p
    }

    /// Iguais a menos do arredondamento da composição em camadas sobrepostas (até 4 níveis
    /// por canal).
    fn same_look(a: &Pixmap, b: &Pixmap) -> bool {
        a.data()
            .iter()
            .zip(b.data())
            .all(|(x, y)| x.abs_diff(*y) <= 4)
    }

    fn empty(p: &Pixmap) -> bool {
        p.pixels().iter().all(|c| c.alpha() == 0)
    }

    /// Tema `name` com uma versão só: `open` e `close`, em durações fixas.
    fn moving(name: &str, open: OpenMotion, close: CloseMotion) -> Skin {
        let mut theme = builtin_catalog().resolve(name).expect(name);
        theme.motion = ThemeMotion {
            variants: vec![MotionVariant {
                open,
                close,
                open_ms: Some(300),
                close_ms: Some(240),
                stagger_ms: None,
                close_stagger_ms: None,
                ..MotionVariant::from_legacy(&theme.animation)
            }],
            ..ThemeMotion::default()
        };
        Skin::new(theme)
    }

    #[test]
    fn cada_abertura_termina_no_quadro_parado_e_o_meio_difere() {
        for theme in ["jellykit", "cyberpunk"] {
            for open in OpenMotion::ALL {
                let skin = moving(theme, open, CloseMotion::Fadeout);
                let total = skin.open_animation_ms(8);
                let still = frame(&skin, Some(3), Some(false), &[], total + 1000.0);
                assert!(!empty(&still), "{theme}/{open:?}: parado vazio");
                let end = frame(&skin, Some(3), Some(false), &[], total);
                assert!(end.data() == still.data(), "{theme}/{open:?}: fim ≠ parado");
                let mid = frame(&skin, Some(3), Some(false), &[], total * 0.5);
                assert!(
                    mid.data() != still.data(),
                    "{theme}/{open:?}: meio = parado"
                );
                let again = frame(&skin, Some(3), Some(false), &[], total * 0.5);
                assert!(
                    mid.data() == again.data(),
                    "{theme}/{open:?}: determinístico"
                );
            }
        }
    }

    #[test]
    fn cada_fechamento_parte_do_parado_e_termina_invisivel() {
        for theme in ["jellykit", "cyberpunk"] {
            for close in CloseMotion::ALL {
                let skin = moving(theme, OpenMotion::Fade, close);
                let total = skin.close_animation_ms(8);
                assert!(total >= 240.0, "{theme}/{close:?}: {total}");
                let still = settled(&skin, Some(3), Some(false), &[]);
                let start = closing(&skin, Some(3), Some(false), 0.0);
                // O parado vem das camadas compostas; o fechamento desenha direto: só o
                // arredondamento da composição pode diferir (medido: até 3 níveis).
                assert!(
                    same_look(&start, &still),
                    "{theme}/{close:?}: começo ≠ parado"
                );
                // No meio da duração de um item (240 ms): o atraso entre itens é o da
                // abertura (como no canvas) e pode passar do tempo do menu.
                let mid = closing(&skin, Some(3), Some(false), 120.0);
                assert!(
                    mid.data() != still.data(),
                    "{theme}/{close:?}: meio = parado"
                );
                assert!(!empty(&mid), "{theme}/{close:?}: meio vazio");
                assert!(
                    empty(&closing(&skin, Some(3), Some(false), total)),
                    "{theme}/{close:?}: fim visível"
                );
                assert!(empty(&closing(&skin, None, None, f32::NAN)));
            }
        }
    }

    #[test]
    fn efeitos_do_menu_e_do_item_aparecem_no_meio() {
        let still_of = |skin: &Skin| settled(skin, None, None, &[]);
        // Íris: perto do fim do fechamento, o círculo já passou para dentro dos itens, mas
        // ainda sobra algo no meio.
        let skin = moving("cyberpunk", OpenMotion::Fade, CloseMotion::Irisclose);
        let mid = closing(&skin, None, None, 240.0 * 0.9);
        assert!(!empty(&mid));
        let still = still_of(&skin);
        let (x, y) = item_at(1);
        assert!(still.pixel(x as u32, y as u32).expect("dentro").alpha() > 0);
        assert_eq!(mid.pixel(x as u32, y as u32).expect("dentro").alpha(), 0);
        // Varredura de cima: na metade, a parte de baixo ainda não apareceu.
        let skin = moving("jellykit", OpenMotion::Scan, CloseMotion::Fadeout);
        let half = frame(&skin, None, None, &[], skin.open_animation_ms(8) * 0.4);
        let (x, y) = item_at(4);
        assert_eq!(half.pixel(x as u32, y as u32).expect("dentro").alpha(), 0);
        let (x, y) = item_at(0);
        assert!(half.pixel(x as u32, y as u32).expect("dentro").alpha() > 0);
        // Brilho: o item acende mais claro que parado.
        let skin = moving("noturno", OpenMotion::Glowseq, CloseMotion::Fadeout);
        let lit = frame(&skin, None, None, &[], 60.0);
        let sum = |p: &Pixmap| -> u64 {
            p.pixels()
                .iter()
                .map(|c| u64::from(c.red()) + u64::from(c.green()) + u64::from(c.blue()))
                .sum()
        };
        let lit_alpha: u64 = lit.pixels().iter().map(|c| u64::from(c.alpha())).sum();
        let still = still_of(&skin);
        let still_alpha: u64 = still.pixels().iter().map(|c| u64::from(c.alpha())).sum();
        // Por unidade de opacidade (o item ainda está esmaecido).
        assert!(sum(&lit) * still_alpha > sum(&still) * lit_alpha);
    }

    #[test]
    fn intensidade_zero_abre_parado_e_fecha_na_hora_e_o_dobro_dura_o_dobro() {
        let mut skin = moving("memphis", OpenMotion::Zigzag, CloseMotion::Scatter);
        let normal_open = skin.open_animation_ms(8);
        let normal_close = skin.close_animation_ms(8);
        let periods = |skin: &Skin| {
            (
                skin.ambient.focus.as_ref().map(|f| f.period_ms),
                skin.ambient.ambient.map(|(_, k)| k),
            )
        };
        let (normal_focus, normal_loop) = periods(&skin);
        assert!(normal_focus.is_some());
        let still = settled(&skin, Some(2), None, &[]);
        skin.set_motion(0.0, 1.0);
        assert_eq!(skin.open_animation_ms(8), 0.0);
        assert_eq!(skin.close_animation_ms(8), 0.0);
        let first = frame(&skin, Some(2), None, &[], 1.0);
        assert!(first.data() == still.data());
        assert!(empty(&closing(&skin, Some(2), None, 0.0)));
        skin.set_motion(2.0, 1.0);
        assert_eq!(skin.open_animation_ms(8), normal_open * 2.0);
        assert_eq!(skin.close_animation_ms(8), normal_close * 2.0);
        // Foco e loop também seguem o tempo (o período dobra), como os outros momentos.
        let (focus, ambient) = periods(&skin);
        assert_eq!(focus, normal_focus.map(|p| p * 2.0));
        assert_eq!(ambient, normal_loop.map(|k| k * 2.0));
        skin.set_motion(f32::NAN, 1.0);
        assert_eq!(skin.open_animation_ms(8), normal_open);
    }

    #[test]
    fn half_speed_doubles_open_duration() {
        let mut skin = moving("memphis", OpenMotion::Elastic, CloseMotion::Scatter);
        skin.set_motion(1.0, 1.0);
        let normal = skin.open_animation_ms(8);
        assert!(normal > 0.0);
        // Velocidade 0,5× = tempo 2: a abertura inteira (com o atraso entre itens) dobra.
        skin.set_motion(2.0, 1.0);
        assert_eq!(skin.open_animation_ms(8), normal * 2.0);
        assert_eq!(skin.time_scale(), 2.0);
        assert_eq!(skin.amplitude(), 1.0);
        // A amplitude não mexe no tempo.
        skin.set_motion(2.0, 0.5);
        assert_eq!(skin.open_animation_ms(8), normal * 2.0);
    }

    #[test]
    fn amplitude_scales_transform_not_time() {
        let mut skin = moving("memphis", OpenMotion::Elastic, CloseMotion::Scatter);
        let full_ms = skin.open_animation_ms(8);
        // No quadro de 55% do "Elástico", o item está em `scale(1.18)`, já opaco.
        let mid = |skin: &Skin| {
            let ms = skin.timeline.open_ms * 0.55;
            skin.timeline.looks(Moment::Open(ms), 8).items[0].1
        };
        let full = mid(&skin);
        assert!((full.xf.sx - 1.18).abs() < 1e-4, "{full:?}");
        skin.set_motion(1.0, 0.5);
        let half = mid(&skin);
        assert!((half.xf.sx - 1.09).abs() < 1e-4, "{half:?}");
        assert!((half.xf.sy - 1.09).abs() < 1e-4, "{half:?}");
        assert_eq!(half.opacity, full.opacity, "a opacidade fica intacta");
        assert_eq!(skin.open_animation_ms(8), full_ms, "a duração não muda");
        // Amplitude 1 é o movimento de antes.
        skin.set_motion(1.0, 1.0);
        assert_eq!(mid(&skin), full);
    }

    #[test]
    fn zero_time_scale_is_instant_close() {
        let mut skin = moving("memphis", OpenMotion::Elastic, CloseMotion::Scatter);
        // Sem foco nem loop, o quadro final da abertura não muda com o tempo.
        skin.set_motion_loop(false);
        let still = settled(&skin, None, None, &[]);
        skin.set_motion(0.0, 1.0);
        assert_eq!(skin.open_animation_ms(8), 0.0);
        assert_eq!(skin.close_animation_ms(8), 0.0);
        assert_eq!(skin.fusion_ms(), 0.0);
        // O primeiro quadro da abertura já é o final, e o fechamento some na hora.
        assert!(frame(&skin, None, None, &[], 1.0).data() == still.data());
        assert!(empty(&closing(&skin, Some(2), None, 0.0)));
        // Com a amplitude em 0,5 também: o tempo zero vence.
        skin.set_motion(0.0, 0.5);
        assert!(frame(&skin, None, None, &[], 1.0).data() == still.data());
        assert!(empty(&closing(&skin, Some(2), None, 0.0)));
    }

    #[test]
    fn estilo_classico_fecha_pelo_caminho_inverso() {
        let skin = legacy_skin();
        let total = skin.close_animation_ms(8);
        assert!(total > 0.0);
        let still = settled(&skin, Some(1), Some(false), &[]);
        assert!(closing(&skin, Some(1), Some(false), 0.0).data() == still.data());
        let mid = closing(&skin, Some(1), Some(false), total * 0.5);
        assert!(mid.data() != still.data() && !empty(&mid));
        assert!(empty(&closing(&skin, Some(1), Some(false), total)));
    }

    // ------------------------------------------------------------------- foco, seleção, loop

    /// Tema `name` com uma versão só, ajustada por `edit` (abre esmaecendo em 300 ms e fecha
    /// esmaecendo em 240 ms, sem loop).
    fn versioned(name: &str, edit: impl FnOnce(&mut MotionVariant)) -> Skin {
        let mut theme = builtin_catalog().resolve(name).expect(name);
        let mut v = MotionVariant {
            open: OpenMotion::Fade,
            close: CloseMotion::Fadeout,
            open_ms: Some(300),
            close_ms: Some(240),
            stagger_ms: Some(0),
            close_stagger_ms: Some(0),
            ..MotionVariant::from_legacy(&theme.animation)
        };
        edit(&mut v);
        theme.motion = ThemeMotion {
            variants: vec![v],
            ..ThemeMotion::default()
        };
        Skin::new(theme)
    }

    fn live(skin: &Skin, hovered: Option<usize>, f: MenuFrame) -> Pixmap {
        let l = layout(8, 1.0);
        let mut p = Pixmap::new(392, 392).expect("pixmap");
        skin.render_menu_frame(&mut p.as_mut(), &l, &LABELS, &[], hovered, None, f);
        p
    }

    /// Menu aberto e parado, `focus` ms depois de o item ganhar o foco e `after` ms depois do
    /// fim da abertura.
    fn open_at(skin: &Skin, after: f32, focus: f32) -> MenuFrame {
        MenuFrame {
            since_open_ms: skin.open_animation_ms(8) + after,
            since_focus_ms: focus,
            closing_ms: None,
            chosen: false,
        }
    }

    /// Glyphs próprios do tema no tamanho do menu, com a variante de foco, e os mesmos sem a
    /// origem: só o cache parado, sem ciclo.
    fn own_icons(skin: &Skin, names: &[&str]) -> (Vec<RadialIcon>, Vec<RadialIcon>) {
        let t = skin.theme();
        let size = skin.icon_px(&layout(8, 1.0));
        let built: Vec<RadialIcon> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let normal = RadialIcon::glyph(n, &t.icons, size, t.item.icon).expect("glyph");
                let color = t.item_focus.icon.get(i).copied().unwrap_or(t.item.icon);
                let focus = RadialIcon::glyph(n, &t.icons, size, color).expect("glyph");
                (*RadialIcon::with_focus(normal, focus)).clone()
            })
            .collect();
        let still = built
            .iter()
            .map(|icon| {
                let mut icon = icon.clone();
                icon.source = None;
                icon.focused_glyph = icon.focused_glyph.take().map(|f| {
                    let mut f = (*f).clone();
                    f.source = None;
                    std::sync::Arc::new(f)
                });
                icon
            })
            .collect();
        (built, still)
    }

    fn live_icons(
        skin: &Skin,
        hovered: Option<usize>,
        f: MenuFrame,
        icons: &[RadialIcon],
    ) -> Pixmap {
        let l = layout(8, 1.0);
        let refs: Vec<Option<&RadialIcon>> = icons.iter().map(Some).collect();
        let mut p = Pixmap::new(392, 392).expect("pixmap");
        skin.render_menu_frame(&mut p.as_mut(), &l, &LABELS, &refs, hovered, None, f);
        p
    }

    #[test]
    fn icone_faz_um_ciclo_ao_ganhar_foco_e_volta_ao_cache() {
        const NAMES: [&str; 8] = [
            "excluir",
            "historico",
            "config",
            "ditado",
            "copiar",
            "colar",
            "ia",
            "apps",
        ];
        for theme in [
            "toolbox",
            "jellykit",
            "bauhaus",
            "cyberpunk",
            "pixel",
            "bege",
        ] {
            let mut skin = Skin::new(builtin_catalog().resolve(theme).expect(theme));
            let (own, still) = own_icons(&skin, &NAMES);
            for h in [0, 1, 2] {
                let cycle = skin.focus_icon_ms(Some(&own[h]));
                assert!(cycle > 0.0, "{theme} {}: sem ciclo", NAMES[h]);
                // Meio do ciclo: o ícone em foco muda; o resto do menu é o mesmo.
                let at = |ms: f32, icons: &[RadialIcon], skin: &Skin| {
                    live_icons(skin, Some(h), open_at(skin, 50.0, ms), icons)
                };
                let mid = 0.35 * glyphs::FOCUS_CYCLE_MS;
                assert!(
                    at(mid, &own, &skin).data() != at(mid, &still, &skin).data(),
                    "{theme} {}: o ícone não animou",
                    NAMES[h]
                );
                // Fim do ciclo: igual ao glyph parado do cache.
                assert!(
                    at(cycle, &own, &skin).data() == at(cycle, &still, &skin).data(),
                    "{theme} {}: não voltou ao parado",
                    NAMES[h]
                );
            }
            // Sem foco nada anima; com o tempo 0, o ícone fica parado.
            let none = |icons: &[RadialIcon], skin: &Skin| {
                live_icons(skin, None, open_at(skin, 50.0, 300.0), icons)
            };
            assert!(none(&own, &skin).data() == none(&still, &skin).data());
            skin.set_motion(0.0, 1.0);
            let f = open_at(&skin, 50.0, 300.0);
            assert!(
                live_icons(&skin, Some(0), f, &own).data()
                    == live_icons(&skin, Some(0), f, &still).data()
            );
        }
    }

    #[test]
    fn ciclo_do_icone_pede_quadros_so_enquanto_dura() {
        let mut skin = Skin::toolbox();
        skin.set_motion_loop(false);
        // Sem foco cíclico nem loop: só a abertura e o ciclo do ícone pedem quadros.
        skin.ambient = Ambient::still(BarsStyle::Bars);
        let (own, _) = own_icons(&skin, &["excluir", "apps", "mais", "play"]);
        let [excluir, apps, mais, play] = [0, 1, 2, 3].map(|i| Some(&own[i]));
        // O ciclo é o do ícone em foco: 1.100 ms; nos quadrados de `apps`, com o atraso.
        let cycle = skin.focus_icon_ms(excluir);
        assert_eq!(cycle, glyphs::FOCUS_CYCLE_MS);
        assert_eq!(skin.focus_icon_ms(apps), glyphs::focus_cycle_max_ms(1.0));
        let at = |ms: f32| open_at(&skin, 10.0, ms);
        assert!(skin.menu_animating(8, Some(3), excluir, &at(0.0)));
        assert!(skin.menu_animating(8, Some(3), excluir, &at(cycle - 1.0)));
        assert!(!skin.menu_animating(8, Some(3), excluir, &at(cycle)));
        assert!(skin.menu_animating(8, Some(3), apps, &at(cycle)));
        assert!(!skin.menu_animating(8, None, excluir, &at(0.0)));
        // Glyph vetorial sem ciclo próprio pulsa inteiro pelo mesmo 1.100 ms.
        for icon in [mais, play] {
            assert_eq!(skin.focus_icon_ms(icon), glyphs::FOCUS_CYCLE_MS);
            assert!(skin.menu_animating(8, Some(3), icon, &at(0.0)));
            assert!(!skin.menu_animating(8, Some(3), icon, &at(cycle)));
        }
        // Ícone do sistema ou item sem ícone: nenhum quadro.
        let system = RadialIcon::new(4, 4, [200, 30, 30, 255].repeat(16)).expect("ícone");
        for icon in [Some(&system), None] {
            assert_eq!(skin.focus_icon_ms(icon), 0.0);
            assert!(!skin.menu_animating(8, Some(3), icon, &at(0.0)));
        }
        // Intensidade 2: o ciclo dura o dobro.
        skin.set_motion(2.0, 1.0);
        skin.ambient = Ambient::still(BarsStyle::Bars);
        assert_eq!(skin.focus_icon_ms(excluir), 2.0 * cycle);
        assert!(skin.menu_animating(8, Some(3), excluir, &open_at(&skin, 10.0, cycle)));
        // Em pixel, todo glyph próprio anda em passos por 1.100 ms, mesmo sem ciclo vetorial.
        let pixel = Skin::new(builtin_catalog().resolve("pixel").expect("pixel"));
        let (own, _) = own_icons(&pixel, &["mais", "excluir"]);
        for icon in &own {
            assert_eq!(pixel.focus_icon_ms(Some(icon)), glyphs::FOCUS_CYCLE_MS);
        }
        // Rótulo dentro do item: o tema não desenha o ícone, então nada anima.
        let mut theme = builtin_catalog().resolve("toolbox").expect("toolbox");
        theme.label.position = LabelPosition::Inside;
        let inside = Skin::new(theme);
        if !inside.classic() {
            let (own, _) = own_icons(&inside, &["excluir"]);
            assert_eq!(inside.focus_icon_ms(Some(&own[0])), 0.0);
        }
    }

    #[test]
    fn camadas_do_menu_parado_se_refazem_quando_muda_o_que_mostram() {
        let icon = RadialIcon::new(4, 4, [200, 30, 30, 255].repeat(16)).expect("ícone");
        let icons = [Some(&icon); 8];
        let fresh = || versioned("cyberpunk", |v| v.ambient = LoopMotion::Glitchbars);
        let skin = fresh();
        // Um `Skin` só, mudando o foco, o botão de voltar e os ícones; cada quadro igual ao
        // de um `Skin` novo (sem camadas guardadas).
        let no_icons: &[Option<&RadialIcon>] = &[];
        let cases = [
            (Some(2), None, no_icons),
            (Some(5), None, no_icons),
            (Some(5), Some(true), no_icons),
            (Some(5), Some(false), &icons[..]),
            (None, None, &icons[..]),
        ];
        for (hovered, back, icons) in cases {
            let a = frame(&skin, hovered, back, icons, 5000.0);
            let b = frame(&fresh(), hovered, back, icons, 5000.0);
            assert!(a.data() == b.data(), "{hovered:?}/{back:?}");
        }
        // O loop continua andando com as camadas guardadas.
        let a = live(&skin, Some(1), open_at(&skin, 100.0, 0.0));
        let b = live(&skin, Some(1), open_at(&skin, 700.0, 0.0));
        assert!(a.data() != b.data());
        assert!(b.data() == live(&fresh(), Some(1), open_at(&skin, 700.0, 0.0)).data());
    }

    #[test]
    fn rascunho_do_filtro_nao_deixa_sobras_entre_quadros() {
        for focus in [FocusMotion::Glow, FocusMotion::Invert, FocusMotion::Rgbjit] {
            let skin = versioned("noturno", |v| v.focus = focus);
            let fresh = versioned("noturno", |v| v.focus = focus);
            for (hovered, ms) in [(Some(1), 300.0), (Some(6), 450.0), (Some(1), 900.0)] {
                let f = open_at(&skin, 0.0, ms);
                let a = live(&skin, hovered, f);
                let b = live(&fresh, hovered, f);
                // `fresh` também guarda camadas: compara com um terceiro, novo a cada vez.
                let c = live(&versioned("noturno", |v| v.focus = focus), hovered, f);
                assert!(a.data() == c.data(), "{focus:?} {hovered:?} {ms}");
                assert!(b.data() == c.data(), "{focus:?} {hovered:?} {ms}");
            }
        }
    }

    #[test]
    fn foco_de_cada_versao_cicla_no_item_em_foco() {
        for focus in FocusMotion::ALL {
            let skin = versioned("jellykit", |v| v.focus = focus);
            let (_, _, period) = motion::focus_spec(focus);
            let at = |ms: f32| live(&skin, Some(3), open_at(&skin, 0.0, ms));
            let first = at(0.0);
            assert!(
                (1..10).any(|k| at(period * k as f32 / 10.0).data() != first.data()),
                "{focus:?}: o foco não muda no ciclo"
            );
            assert!(
                at(period).data() == first.data(),
                "{focus:?}: não volta no período"
            );
            // Sem item em foco, nada muda com o tempo.
            let a = live(&skin, None, open_at(&skin, 0.0, 0.0));
            let b = live(&skin, None, open_at(&skin, 0.0, period / 2.0));
            assert!(a.data() == b.data(), "{focus:?}: anima sem foco");
        }
        // As fatias do visual original também (o foco da versão antiga é `grow`).
        let skin = Skin::toolbox();
        let a = live(&skin, Some(1), open_at(&skin, 0.0, 0.0));
        let b = live(&skin, Some(1), open_at(&skin, 0.0, 700.0));
        assert!(a.data() != b.data());
    }

    #[test]
    fn selecao_e_onda_animam_no_fechamento_depois_da_escolha() {
        for select in SelectMotion::ALL {
            let skin = versioned("noturno", |v| v.select = select);
            assert!(skin.closing_ms(8, true) >= motion::SELECT_MS);
            assert_eq!(skin.closing_ms(8, false), 240.0);
            let at = |ms: f32, chosen: bool| {
                live(
                    &skin,
                    Some(2),
                    MenuFrame {
                        closing_ms: Some(ms),
                        chosen,
                        ..MenuFrame::default()
                    },
                )
            };
            assert!(
                [20.0, 60.0, 100.0, 140.0, 180.0]
                    .iter()
                    .any(|ms| at(*ms, true).data() != at(*ms, false).data()),
                "{select:?}: a seleção não aparece"
            );
        }
        let plain = versioned("noturno", |v| v.burst = false);
        let burst = versioned("noturno", |v| v.burst = true);
        assert_eq!(burst.closing_ms(8, true), motion::BURST_MS);
        let f = MenuFrame {
            closing_ms: Some(60.0),
            chosen: true,
            ..MenuFrame::default()
        };
        assert!(live(&plain, Some(2), f).data() != live(&burst, Some(2), f).data());
        // A onda sai no tom de destaque, num raio de 32 px × escala da onda em volta do item.
        let (x, y) = item_at(2);
        let p = live(
            &burst,
            Some(2),
            MenuFrame {
                closing_ms: Some(0.0),
                ..f
            },
        );
        let r = 30.5 * ANIM_K * 0.5;
        let lit = (0..16).any(|k| {
            let a = k as f32 * TAU / 16.0;
            let c = p.pixel((x + r * a.cos()) as u32, (y + r * a.sin()) as u32);
            c.is_some_and(|c| c.alpha() > 0)
        });
        assert!(lit);
    }

    #[test]
    fn cada_loop_anima_com_o_menu_aberto_e_some_no_fechamento() {
        let plain = versioned("jellykit", |v| v.ambient = LoopMotion::None);
        for kind in LoopMotion::ALL {
            if kind == LoopMotion::None {
                continue;
            }
            let mut skin = versioned("jellykit", |v| v.ambient = kind);
            let first = live(&skin, None, open_at(&skin, 0.0, 0.0));
            assert!(
                [100.0, 250.0, 500.0, 700.0, 1100.0, 1700.0, 2900.0, 4100.0]
                    .iter()
                    .any(|ms| live(&skin, None, open_at(&skin, *ms, 0.0)).data() != first.data()),
                "{kind:?}: o loop não anima"
            );
            assert!(
                first.data() != live(&plain, None, open_at(&plain, 0.0, 0.0)).data()
                    || live(&skin, None, open_at(&skin, 500.0, 0.0)).data()
                        != live(&plain, None, open_at(&plain, 500.0, 0.0)).data(),
                "{kind:?}: o loop não aparece"
            );
            // No primeiro quadro do fechamento o loop já não está lá.
            let closing = MenuFrame {
                closing_ms: Some(0.0),
                ..MenuFrame::default()
            };
            assert!(
                live(&skin, None, closing).data() == live(&plain, None, closing).data(),
                "{kind:?}: o loop continua fechando"
            );
            // Loop desligado: o menu parado não muda e não pede quadros.
            skin.set_motion_loop(false);
            let a = live(&skin, None, open_at(&skin, 0.0, 0.0));
            let b = live(&skin, None, open_at(&skin, 700.0, 0.0));
            assert!(a.data() == b.data(), "{kind:?}: anima com o loop desligado");
            assert!(!skin.menu_animating(8, None, None, &open_at(&skin, 0.0, 0.0)));
        }
    }

    #[test]
    fn quadros_so_enquanto_algo_anima() {
        let mut skin = versioned("bauhaus", |v| {
            v.ambient = LoopMotion::Rotsq;
            v.focus = FocusMotion::Tilt;
        });
        let opening = MenuFrame {
            since_open_ms: 100.0,
            ..MenuFrame::default()
        };
        assert!(skin.menu_animating(8, None, None, &opening));
        // Aberto e parado: o loop pede quadros, com ou sem foco.
        assert!(skin.menu_animating(8, None, None, &open_at(&skin, 10.0, 0.0)));
        skin.set_motion_loop(false);
        assert!(!skin.menu_animating(8, None, None, &open_at(&skin, 10.0, 0.0)));
        // Só o foco: enquanto houver um item em foco.
        assert!(skin.menu_animating(8, Some(4), None, &open_at(&skin, 10.0, 0.0)));
        assert!(!skin.menu_animating(8, Some(9), None, &open_at(&skin, 10.0, 0.0)));
        // Fechando: até o fim do fechamento (ou da seleção, se foi uma escolha), não depois.
        let closing = |ms: f32, chosen: bool| MenuFrame {
            closing_ms: Some(ms),
            chosen,
            ..MenuFrame::default()
        };
        assert!(skin.menu_animating(8, Some(4), None, &closing(239.0, false)));
        assert!(!skin.menu_animating(8, Some(4), None, &closing(240.0, false)));
        assert!(skin.menu_animating(8, Some(4), None, &closing(300.0, true)));
        assert!(!skin.menu_animating(8, Some(4), None, &closing(motion::SELECT_MS, true)));
        // Intensidade 0 ("Sem" ou o "Reduzir movimento" do KDE): nenhum quadro extra.
        skin.set_motion_loop(true);
        skin.set_motion(0.0, 1.0);
        let first = MenuFrame {
            since_open_ms: 1.0,
            ..MenuFrame::default()
        };
        assert!(!skin.menu_animating(8, Some(4), None, &first));
        assert_eq!(skin.closing_ms(8, true), 0.0);
        assert_eq!(skin.pill_entry_ms(), 0.0);
        let a = live(&skin, Some(4), first);
        let b = live(
            &skin,
            Some(4),
            MenuFrame {
                since_focus_ms: 600.0,
                since_open_ms: 5000.0,
                ..first
            },
        );
        assert!(a.data() == b.data());
    }

    #[test]
    fn fatias_seguem_a_abertura_e_o_fechamento_da_versao() {
        let skin = versioned("toolbox", |v| {
            v.open = OpenMotion::Spotlight;
            v.close = CloseMotion::Blurout;
        });
        let legacy = legacy_skin();
        let total = skin.open_animation_ms(8);
        assert_eq!(total, 300.0);
        let still = settled(&skin, Some(1), Some(false), &[]);
        // Parado, igual ao visual original.
        assert!(still.data() == settled(&legacy, Some(1), Some(false), &[]).data());
        let mid = frame(&skin, Some(1), Some(false), &[], total * 0.5);
        assert!(!empty(&mid) && mid.data() != still.data());
        // O holofote começa menor e desfocado: o meio difere da abertura original.
        let legacy_mid = frame(
            &legacy,
            Some(1),
            Some(false),
            &[],
            legacy.open_animation_ms(8) * 0.5,
        );
        assert!(mid.data() != legacy_mid.data());
        assert!(closing(&skin, Some(1), Some(false), 0.0).data() == still.data());
        let out = closing(&skin, Some(1), Some(false), 120.0);
        assert!(!empty(&out) && out.data() != still.data());
        assert!(empty(&closing(&skin, Some(1), Some(false), 240.0)));
        // Um movimento por item (salta do cursor) nas fatias.
        let pop = versioned("toolbox", |v| {
            v.open = OpenMotion::Pop;
            v.stagger_ms = Some(40);
        });
        let a = frame(&pop, None, None, &[], 60.0);
        let b = frame(&pop, None, None, &[], 200.0);
        assert!(!empty(&a) && a.data() != b.data());
    }

    #[test]
    fn entrada_da_pilula_de_cada_versao() {
        for pill in PillMotion::ALL {
            let skin = versioned("memphis", |v| v.pill = pill);
            let total = skin.pill_entry_ms();
            assert_eq!(total, motion::PILL_MS);
            let (w, h) = skin.pill_size("Reescrevendo");
            let mut base = Pixmap::new(w, h).expect("pílula");
            skin.render_pill(&mut base.as_mut(), "Reescrevendo", 1.0, 0.25);
            let entered = |ms: f32| {
                let mut p = base.clone();
                skin.pill_entry(&mut p.as_mut(), ms, 1.0);
                p
            };
            assert!(
                entered(total).data() == base.data(),
                "{pill:?}: fim ≠ parada"
            );
            assert!(
                [0.0, total * 0.25, total * 0.5]
                    .iter()
                    .any(|ms| entered(*ms).data() != base.data()),
                "{pill:?}: não anima"
            );
        }
    }

    #[test]
    fn barras_da_gravacao_no_estilo_da_versao_e_altura_pelo_nivel() {
        let mut widths = Vec::new();
        for bars in BarsStyle::ALL {
            let skin = versioned("pixel", |v| v.bars = bars);
            let (w, h) = skin.pill_recording_size();
            widths.push(w);
            let at = |level: f32| {
                let mut p = Pixmap::new(w, h).expect("pílula");
                skin.render_pill_recording(&mut p.as_mut(), 1.0, 0.3, Some(level));
                p
            };
            let (quiet, loud) = (at(0.0), at(1.0));
            assert!(
                quiet.data() != loud.data(),
                "{bars:?}: o nível não muda nada"
            );
            let c = skin.theme().recording.bars;
            let ink = |p: &Pixmap| {
                p.pixels()
                    .iter()
                    .map(|px| px.demultiply())
                    .filter(|px| close([px.red(), px.green(), px.blue()], [c.r, c.g, c.b]))
                    .count()
            };
            if bars != BarsStyle::Dots {
                assert!(ink(&loud) > ink(&quiet), "{bars:?}: alto não é mais alto");
            }
        }
        // Cada estilo tem a sua largura (barras, blocos, pontos, onda fina).
        widths.sort_unstable();
        widths.dedup();
        assert_eq!(widths.len(), 4);
    }

    // Leva 3b, Task 12: número no canto para apps com várias janelas em qualquer tema.
    #[test]
    fn custom_item_badges_render_in_classic_and_modern_themes() {
        let catalog = crate::builtin_catalog();
        for name in ["toolbox", "bege"] {
            let mut skin = Skin::new(catalog.resolve(name).expect("tema"));
            let geom = crate::layout(4, 1.0);
            let side = (geom.center.0 * 2.0).ceil() as u32;
            let labels = ["Firefox", "Konsole", "Dolphin", "Mais…"];
            let frame = MenuFrame {
                since_open_ms: 1000.0,
                ..MenuFrame::default()
            };

            let mut without = Pixmap::new(side, side).expect("pix");
            skin.render_menu_frame(
                &mut without.as_mut(),
                &geom,
                &labels,
                &[],
                None,
                None,
                frame,
            );

            skin.set_item_badges(&[Some("3".into()), None, None, Some("+2".into())]);
            let mut with = Pixmap::new(side, side).expect("pix");
            skin.render_menu_frame(&mut with.as_mut(), &geom, &labels, &[], None, None, frame);
            assert_ne!(
                without.data(),
                with.data(),
                "tema {name}: badge customizado deve ser desenhado"
            );

            // Limpar os badges devolve o desenho original (cache invalidado).
            skin.set_item_badges(&[]);
            let mut cleared = Pixmap::new(side, side).expect("pix");
            skin.render_menu_frame(
                &mut cleared.as_mut(),
                &geom,
                &labels,
                &[],
                None,
                None,
                frame,
            );
            assert_eq!(
                without.data(),
                cleared.data(),
                "tema {name}: limpar badge deve restaurar desenho original"
            );
        }
    }

    #[test]
    fn thumbnail_hint_tells_how_to_close_a_window_on_every_page() {
        let close = "Botão direito / Y: fechar janela";
        let single = thumbnail_hint((0, 1), close);
        assert_eq!(single, format!("Solte no centro para cancelar  ·  {close}"));
        let paged = thumbnail_hint((1, 3), close);
        assert_eq!(paged, format!("2 / 3  ·  Roda muda a página  ·  {close}"));
    }

    #[test]
    fn the_thumbnail_frame_draws_the_close_hint_it_is_given() {
        let skin = Skin::new(crate::builtin_catalog().resolve("noturno").expect("tema"));
        let layout = crate::thumbnail_layout::ThumbnailLayout::new(800.0, 600.0, 1);
        let draw = |hint: &str| {
            let mut pix = Pixmap::new(800, 600).expect("pix");
            skin.render_window_thumbnails_with_hint(
                &mut pix.as_mut(),
                layout,
                1.0,
                &[],
                None,
                (0, 1),
                hint,
            );
            pix
        };
        assert_ne!(
            draw("Botão direito / X: fechar janela").data(),
            draw("Botão direito: fechar janela").data(),
            "a linha de ajuda muda com o botão que fecha"
        );
    }

    #[test]
    fn thumbnail_card_debug_redacts_title_and_app() {
        let card = ThumbnailCard {
            title: "Extrato Bancário Secreto",
            app: "Navegador Privado",
            image: None,
            icon: None,
        };
        let dbg = format!("{card:?}");
        assert!(!dbg.contains("Extrato"), "{dbg}");
        assert!(!dbg.contains("Secreto"), "{dbg}");
        assert!(!dbg.contains("Navegador"), "{dbg}");
    }

    #[test]
    fn thumbnail_switcher_wears_the_theme_veil_card_and_hard_shadow() {
        let catalog = crate::builtin_catalog();
        let layout = crate::thumbnail_layout::ThumbnailLayout::new(800.0, 600.0, 2);
        let cards = [
            ThumbnailCard {
                title: "A",
                app: "",
                image: None,
                icon: None,
            },
            ThumbnailCard {
                title: "B",
                app: "",
                image: None,
                icon: None,
            },
        ];
        let draw = |name: &str| {
            let skin = Skin::new(catalog.resolve(name).expect("tema"));
            let mut pix = Pixmap::new(800, 600).expect("pix");
            skin.render_window_thumbnails(&mut pix.as_mut(), layout, 1.0, &cards, None, (0, 1));
            (skin, pix)
        };
        let at = |pix: &Pixmap, x: f32, y: f32| -> [u8; 3] {
            let off = (y as usize * pix.width() as usize + x as usize) * 4;
            [pix.data()[off], pix.data()[off + 1], pix.data()[off + 2]]
        };
        for name in ["memphis", "noturno", "bege"] {
            let (skin, pix) = draw(name);
            let w = &skin.theme().window;
            // Véu: o fundo da janela do tema (alfa alto) no canto da tela.
            let veil = at(&pix, 2.0, 2.0);
            let close = |a: [u8; 3], b: Rgba| {
                a.iter()
                    .zip(b.rgb())
                    .all(|(x, y)| (*x as i16 - y as i16).abs() <= 3)
            };
            // O pixmap guarda a cor pré-multiplicada pelo alfa do véu (222).
            let pre = |c: Rgba| {
                let k = |v: u8| (v as f32 * 222.0 / 255.0).round() as u8;
                Rgba::new(k(c.r), k(c.g), k(c.b), 255)
            };
            assert!(close(veil, pre(w.background)), "{name}: véu {veil:?}");
            // Cartão: o campo da janela.
            let card = layout.card(0, false);
            assert!(
                close(at(&pix, card.left() + 20.0, card.top() + 20.0), w.field),
                "{name}"
            );
        }
        // Memphis tem sombra dura: logo abaixo e à direita do cartão aparece a cor da sombra.
        let (skin, pix) = draw("memphis");
        let s = &skin.theme().window.shadow;
        let card = layout.card(0, false);
        let shade = at(
            &pix,
            card.left() + card.width() / 2.0,
            card.bottom() + s.y - 2.0,
        );
        assert_eq!(shade, s.color.get(0).expect("cor").rgb());
    }

    #[test]
    fn thumbnail_ring_renders_fallback_then_swaps_to_image_and_expands_on_focus() {
        use crate::thumbnail_layout::ThumbnailLayout;

        let skin = Skin::toolbox();
        let layout = ThumbnailLayout::new(800.0, 600.0, 2);
        let icon = RadialIcon::new(16, 16, [40, 180, 90, 255].repeat(16 * 16)).expect("ícone");
        let mut thumb = Pixmap::new(160, 100).expect("thumb");
        thumb.fill(Color::from_rgba8(210, 45, 70, 255));

        let fallback_cards = [
            ThumbnailCard {
                title: "Documento",
                app: "Editor",
                image: None,
                icon: Some(&icon),
            },
            ThumbnailCard {
                title: "Terminal",
                app: "",
                image: None,
                icon: None,
            },
        ];
        let mut fallback = Pixmap::new(800, 600).expect("fallback");
        skin.render_window_thumbnails(
            &mut fallback.as_mut(),
            layout,
            1.0,
            &fallback_cards,
            None,
            (0, 2),
        );

        let with_image_cards = [
            ThumbnailCard {
                title: "Documento",
                app: "Editor",
                image: Some(thumb.as_ref()),
                icon: Some(&icon),
            },
            ThumbnailCard {
                title: "Terminal",
                app: "",
                image: None,
                icon: None,
            },
        ];
        let mut with_image = Pixmap::new(800, 600).expect("with_image");
        skin.render_window_thumbnails(
            &mut with_image.as_mut(),
            layout,
            1.0,
            &with_image_cards,
            None,
            (0, 2),
        );

        let pixel = |pix: &Pixmap, x: f32, y: f32| -> [u8; 4] {
            let off = (y as usize * pix.width() as usize + x as usize) * 4;
            pix.data()[off..off + 4].try_into().unwrap()
        };
        let (cx, cy) = layout.center(0);
        // Antes da imagem chegar, o centro do cartão tem o ícone verde do app.
        assert_eq!(pixel(&fallback, cx, cy - 8.0), [40, 180, 90, 255]);
        // Quando o quadro chega, a área da miniatura troca pela cor da janela.
        assert_eq!(pixel(&with_image, cx, cy - 8.0), [210, 45, 70, 255]);

        // Ao apontar para o cartão 0, ele cresce para a área expandida com a cor de foco.
        let mut focused = Pixmap::new(800, 600).expect("focused");
        skin.render_window_thumbnails(
            &mut focused.as_mut(),
            layout,
            1.0,
            &with_image_cards,
            Some(0),
            (0, 2),
        );
        let exp = layout.card(0, true);
        // A cor de foco vem do tema: o campo da janela puxado para o realce.
        let w = &skin.theme().window;
        let focus = super::mix(w.field, w.highlight, 0.22);
        let focus = [focus.r, focus.g, focus.b, 255];
        assert_eq!(
            pixel(&focused, exp.right() - 6.0, exp.bottom() - 6.0),
            focus
        );
        // Fora do cartão normal, no quadro sem foco, ainda era o véu de fundo (não o cartão).
        assert_ne!(
            pixel(&with_image, exp.right() - 6.0, exp.bottom() - 6.0),
            focus
        );

        // Cartão com `app` vazio em foco não desenha separador solto.
        let mut empty_app = Pixmap::new(800, 600).expect("empty_app");
        skin.render_window_thumbnails(
            &mut empty_app.as_mut(),
            layout,
            1.0,
            &with_image_cards,
            Some(1),
            (0, 2),
        );
        let mut same_app = Pixmap::new(800, 600).expect("same_app");
        let same_cards = [
            ThumbnailCard {
                title: "Documento",
                app: "Editor",
                image: Some(thumb.as_ref()),
                icon: Some(&icon),
            },
            ThumbnailCard {
                title: "Terminal",
                app: "Terminal",
                image: None,
                icon: None,
            },
        ];
        skin.render_window_thumbnails(
            &mut same_app.as_mut(),
            layout,
            1.0,
            &same_cards,
            Some(1),
            (0, 2),
        );
        assert_eq!(empty_app.data(), same_app.data());
    }

    #[test]
    fn thumbnail_card_image_uses_bilinear_smoothing_for_fine_details() {
        use crate::thumbnail_layout::ThumbnailLayout;

        let skin = Skin::toolbox();
        let layout = ThumbnailLayout::new(1920.0, 1080.0, 2);
        // Padrão de listras finas de 1 px (preto e branco) no tamanho do cartão apontado (330×206),
        // desenhado no cartão não focado (230×144): Bilinear gera tons intermediários; Nearest só 0 ou 255.
        let mut stripes = Pixmap::new(330, 206).expect("stripes");
        for y in 0..206u32 {
            for x in 0..330u32 {
                let v = if x % 2 == 0 { 0u8 } else { 255u8 };
                let off = (y as usize * 330 + x as usize) * 4;
                stripes.data_mut()[off..off + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let cards = [ThumbnailCard {
            title: "Editor",
            app: "App",
            image: Some(stripes.as_ref()),
            icon: None,
        }];
        let mut frame = Pixmap::new(1920, 1080).expect("frame");
        skin.render_window_thumbnails(&mut frame.as_mut(), layout, 1.0, &cards, None, (0, 1));

        let (cx, cy) = layout.center(0);
        let y = (cy - 12.0) as usize;
        let x0 = (cx - 50.0) as usize;
        let x1 = (cx + 50.0) as usize;
        let midtones = (x0..x1)
            .filter(|&x| {
                let off = (y * 1920 + x) * 4;
                let r = frame.data()[off];
                let g = frame.data()[off + 1];
                let b = frame.data()[off + 2];
                r == g && g == b && (20..=235).contains(&r)
            })
            .count();
        assert!(
            midtones > 20,
            "esperava tons intermediários do filtro Bilinear sobre listras finas, achou {midtones}"
        );
    }
}
