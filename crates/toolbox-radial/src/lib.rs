//! Geometria e desenho portáveis do menu, das pílulas e do texto, tudo a partir de um tema.
//!
//! [`Skin`] junta o [`Theme`] com as fontes que ele pede, já carregadas; é ele que desenha. As
//! funções soltas (`render_menu`, `render_pill`…) preservam a referência legada do visual
//! `toolbox`, com abertura pop por fração. Elas não usam o pacote D de fábrica atual;
//! para os movimentos e tempos do tema, use [`Skin`].
use std::{
    cell::RefCell,
    collections::HashMap,
    f32::consts::{FRAC_PI_2, TAU},
    rc::Rc,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
};
use tiny_skia::{PixmapMut, PixmapPaint, PixmapRef, Transform};

mod ambient;
pub mod backdrops;
pub mod glyphs;
mod motion;
mod skin;

pub use skin::{ItemLook, MenuFrame, Skin, ThumbnailCard};
pub use toolbox_core::theme::Theme;

/// Duração da abertura do tema padrão (o integrador usa [`Skin::open_animation_ms`]).
pub const OPEN_ANIMATION_MS: u64 = 120;
/// Medidas físicas no pixmap; o centro fica no meio de um tile quadrado.
#[derive(Debug, Clone, Copy)]
pub struct RadialLayout {
    pub center: (f32, f32),
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub n_items: usize,
    pub scale: f32,
}
/// Fora significa entrada inválida/menu vazio; distância longa mantém a direção.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Center,
    Item(usize),
    Outside,
}

/// De onde veio um glyph próprio: o bastante para desenhar um quadro do ciclo de foco.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GlyphSource {
    pub(crate) name: &'static str,
    pub(crate) style: glyphs::GlyphStyle,
    pub(crate) color: toolbox_core::theme::Rgba,
}
// Os `f32` do tratamento vêm de tokens validados do tema (finitos, nunca NaN): a igualdade é
// reflexiva, como `RadialIcon` (que deriva `Eq`) precisa.
impl Eq for GlyphSource {}

/// Ícone já rasterizado: RGBA de 8 bits com alfa pré-multiplicado (o formato do
/// tiny-skia), `width`×`height` pixels. O desenho não sabe de arquivos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadialIcon {
    own_glyph: bool,
    focused_glyph: Option<Arc<Self>>,
    /// Glyph próprio: nome, tratamento e cor, para redesenhar o ciclo de foco (Task 8).
    source: Option<GlyphSource>,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}
impl RadialIcon {
    /// `None` se o buffer não tem exatamente `width * height * 4` bytes ou a área é vazia.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        (width > 0 && height > 0 && rgba.len() == expected).then_some(Self {
            own_glyph: false,
            focused_glyph: None,
            source: None,
            width,
            height,
            rgba,
        })
    }
    /// Ícone de ação com as cores e efeitos próprios, sem recoloração posterior.
    pub fn glyph(
        name: &str,
        theme: &toolbox_core::theme::IconTokens,
        size: u32,
        color: toolbox_core::theme::Rgba,
    ) -> Option<Arc<Self>> {
        type GlyphCache = HashMap<(String, u64, u32, toolbox_core::theme::Rgba), Arc<RadialIcon>>;
        thread_local! {
            static CACHE: RefCell<GlyphCache> = RefCell::new(HashMap::new());
        }
        CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            (
                theme.style as u8,
                theme.cap as u8,
                theme.grid,
                theme.duotone_fill,
            )
                .hash(&mut hash);
            theme.stroke_width.to_bits().hash(&mut hash);
            for effect in [theme.shadow, theme.chromatic, theme.volume] {
                (effect.color, effect.x.to_bits(), effect.y.to_bits()).hash(&mut hash);
            }
            for effect in [theme.glow, theme.tile] {
                (effect.color, effect.radius.to_bits()).hash(&mut hash);
            }
            let key = (name.to_owned(), hash.finish(), size, color);
            if let Some(icon) = cache.get(&key) {
                return Some(icon.clone());
            }
            let style = glyphs::GlyphStyle::from_tokens(theme);
            let pix = glyphs::render_styled(name, size, style, color)?;
            let mut icon = Self::new(size, size, pix.take())?;
            icon.own_glyph = true;
            let name = glyphs::GLYPHS.iter().find(|g| g.name == name)?.name;
            icon.source = Some(GlyphSource { name, style, color });
            let icon = Arc::new(icon);
            // No máximo 8 MiB de buffers RGBA retidos neste cache.
            let bytes: usize = cache.values().map(|icon| icon.rgba.len()).sum();
            if bytes + icon.rgba.len() > 8 * 1024 * 1024 {
                cache.clear();
            }
            cache.insert(key, icon.clone());
            Some(icon)
        })
    }
    /// Associa a variante de foco já rasterizada, sem trabalho durante o desenho.
    pub fn with_focus(icon: Arc<Self>, focused: Arc<Self>) -> Arc<Self> {
        let mut icon = (*icon).clone();
        icon.focused_glyph = Some(focused);
        Arc::new(icon)
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    pub(crate) fn source(&self) -> Option<&GlyphSource> {
        self.source.as_ref()
    }
    /// Quadro do ciclo, já rasterizado, como ícone próprio (sem recoloração).
    pub(crate) fn from_frame(pix: tiny_skia::Pixmap) -> Option<Self> {
        let (w, h) = (pix.width(), pix.height());
        let mut icon = Self::new(w, h, pix.take())?;
        icon.own_glyph = true;
        Some(icon)
    }
}
/// Lado em pixels físicos em que os ícones do tema padrão devem chegar a `render_with_icons`
/// (com tema: [`Skin::icon_px`]).
pub fn icon_px(layout: &RadialLayout) -> u32 {
    with_default_skin(|skin| skin.icon_px(layout))
}

pub fn layout(n_items: usize, scale: f32) -> RadialLayout {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.25, 8.0)
    } else {
        1.0
    };
    RadialLayout {
        center: (196.0 * scale, 196.0 * scale),
        inner_radius: 44.0 * scale,
        outer_radius: 180.0 * scale,
        n_items,
        scale,
    }
}
/// Item zero no topo; limites de fatia seguem no sentido horário.
pub fn hit(layout: &RadialLayout, dx: f32, dy: f32) -> Hit {
    if layout.n_items == 0 || !dx.is_finite() || !dy.is_finite() {
        return Hit::Outside;
    }
    if dx.hypot(dy) < layout.inner_radius {
        return Hit::Center;
    }
    let step = TAU / layout.n_items as f32;
    let angle = (dy.atan2(dx) + FRAC_PI_2 + step / 2.0).rem_euclid(TAU);
    Hit::Item((angle / step).floor() as usize % layout.n_items)
}

/// Distância do centro do menu ao ponto em que a caixa de descrição encosta, em px lógicos:
/// logo depois da coroa das fatias (raio externo 180) e do círculo dos itens dos outros estilos.
pub const DESCRIPTION_ANCHOR: f32 = 188.0;

/// Canto superior esquerdo da caixa de descrição `size` (px lógicos) do item `index` de um menu
/// com `n_items`, relativo ao centro do menu: do lado de fora do item, na direção dele (à direita
/// dos itens da direita, acima do item do topo…). Quem integra ainda a encaixa na tela.
pub fn description_offset(n_items: usize, index: usize, size: (f32, f32)) -> (f32, f32) {
    let n = n_items.max(1);
    let angle = TAU * (index % n) as f32 / n as f32;
    let (dx, dy) = (angle.sin(), -angle.cos());
    let (ax, ay) = (dx * DESCRIPTION_ANCHOR, dy * DESCRIPTION_ANCHOR);
    // Ao lado (|d| > 0,25) a caixa sai para fora; quase alinhada ao eixo, fica centrada nele.
    let side = |d: f32, a: f32, len: f32| {
        if d > 0.25 {
            a
        } else if d < -0.25 {
            a - len
        } else {
            a - len / 2.0
        }
    };
    (side(dx, ax, size.0), side(dy, ay, size.1))
}

thread_local! {
    /// O tema padrão, montado uma vez por thread para as funções soltas.
    static DEFAULT_SKIN: Skin = {
        // A API por fração preserva o desenho legado; o app usa Skin com o pacote do tema.
        let mut theme = toolbox_core::theme::Theme::toolbox();
        theme.motion = toolbox_core::theme::ThemeMotion::default();
        Skin::new(theme)
    };
}

/// Executa `f` com o tema padrão desta thread.
fn with_default_skin<R>(f: impl FnOnce(&Skin) -> R) -> R {
    DEFAULT_SKIN.with(f)
}

/// Referência legada por fração, com abertura pop; para o pacote atual use [`Skin`].
pub fn render(
    pixmap: &mut PixmapMut,
    layout: &RadialLayout,
    labels: &[&str],
    hovered: Option<usize>,
    t_anim: f32,
) {
    render_with_icons(pixmap, layout, labels, &[], hovered, t_anim);
}

/// Referência legada como [`render`], com um ícone opcional por fatia (índice alinhado a `labels`).
/// A fatia com ícone empilha ícone e rótulo; sem ícone o rótulo fica como antes.
pub fn render_with_icons(
    pixmap: &mut PixmapMut,
    layout: &RadialLayout,
    labels: &[&str],
    icons: &[Option<&RadialIcon>],
    hovered: Option<usize>,
    t_anim: f32,
) {
    render_menu(pixmap, layout, labels, icons, hovered, None, t_anim);
}

/// Como `render_with_icons`, com o botão de voltar no centro: `back` é `None` no menu
/// raiz (centro vazio) e `Some(realçado)` num submenu, `true` com o ponteiro sobre ele.
/// Referência legada: `t_anim` é a fração (0..=1) da abertura pop, sem o pacote
/// de fábrica atual. Para os movimentos do tema, use [`Skin::render_menu`].
pub fn render_menu(
    pixmap: &mut PixmapMut,
    layout: &RadialLayout,
    labels: &[&str],
    icons: &[Option<&RadialIcon>],
    hovered: Option<usize>,
    back: Option<bool>,
    t_anim: f32,
) {
    with_default_skin(|skin| {
        skin.render_menu_fraction(pixmap, layout, labels, icons, hovered, back, t_anim);
    });
}

// ---------------------------------------------------------------------------------------------
// Fusão entre temas

/// Duração da fusão ao entrar numa gaveta com outro tema (ou voltar dela), em ms, na
/// velocidade 1×. No canvas (`fusion_board` em `docs/research/fase5-canvas/boards2.py`) ela
/// vai de 22% a 26% de 9 s. O integrador usa [`Skin::fusion_ms`], já na escala do tempo.
pub const FUSION_MS: f32 = 360.0;
/// Escala das formas que saem, no fim da fusão (`zA`: `scale(.85)`).
const FUSION_OUT_SCALE: f32 = 0.85;
/// Escala das formas que entram, no começo da fusão (`zB`: `scale(1.12)`).
const FUSION_IN_SCALE: f32 = 1.12;
/// Curva das formas no canvas (`zA` e `zB`); o fundo (`zBg`) é linear.
const FUSION_EASE: (f32, f32, f32, f32) = (0.3, 0.7, 0.3, 1.0);
/// Desfoque máximo das formas (`blur(6px)` de `zA` no fim e de `zB` no começo), em px lógicos.
pub const FUSION_BLUR_PX: f32 = 6.0;
/// Degraus de desfoque pré-calculados além do nítido (raios 2, 4 e 6 px lógicos).
const BLUR_STEPS: usize = 3;

/// Instante da fusão, como no canvas: o fundo do tema novo entra em progresso linear (`zBg`) e
/// as formas (anel, itens, centro) seguem `cubic-bezier(.3,.7,.3,1)` (`zA` e `zB`): as antigas
/// esmaecem, encolhem e desfocam; as novas aparecem, encolhem até o tamanho delas e ficam
/// nítidas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FusionLook {
    /// Peso do fundo novo, de 0 a 1, linear no tempo (`zBg`).
    pub backdrop_mix: f32,
    /// Opacidade das formas novas, de 0 a 1, na curva (`zB`); as antigas têm `1 − mix` (`zA`).
    pub mix: f32,
    /// Escala das formas antigas em volta do centro delas (de 1 a 0,85).
    pub out_scale: f32,
    /// Escala das formas novas em volta do centro delas (de 1,12 a 1).
    pub in_scale: f32,
    /// Desfoque das formas antigas, de 0 (nítidas) a 1 ([`FUSION_BLUR_PX`]).
    pub out_blur: f32,
    /// Desfoque das formas novas, de 1 a 0.
    pub in_blur: f32,
}

/// A fusão `elapsed_ms` depois de começar, numa fusão de `total_ms`. `None` quando ela acabou
/// (ou não existe: `total_ms` 0, troca seca); antes do começo, o primeiro instante.
pub fn fusion_look(elapsed_ms: f32, total_ms: f32) -> Option<FusionLook> {
    if !(total_ms.is_finite() && total_ms > 0.0) || elapsed_ms >= total_ms {
        return None;
    }
    let t = if elapsed_ms.is_finite() {
        (elapsed_ms / total_ms).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (x1, y1, x2, y2) = FUSION_EASE;
    let e = motion::Ease::Bezier(x1, y1, x2, y2)
        .apply(t)
        .clamp(0.0, 1.0);
    Some(FusionLook {
        backdrop_mix: t,
        mix: e,
        out_scale: 1.0 - (1.0 - FUSION_OUT_SCALE) * e,
        in_scale: FUSION_IN_SCALE - (FUSION_IN_SCALE - 1.0) * e,
        out_blur: e,
        in_blur: 1.0 - e,
    })
}

/// Um nível da fusão, já desenhado em duas partes, e onde o canto de cima à esquerda dele fica
/// no destino, em pixels físicos. O centro do nível é o centro de `size`.
#[derive(Clone, Copy)]
pub struct FusionLevel<'a> {
    /// O fundo do tema ([`Skin::render_backdrop`]), do tamanho `size`: não escala nem desfoca.
    /// `None`: tema sem fundo.
    pub backdrop: Option<PixmapRef<'a>>,
    /// O resto do menu (o quadro de [`Skin::render_menu_frame`] com o fundo à parte), do tamanho
    /// `size` ou numa versão reduzida e desfocada ([`FusionBlur::body`]), que cobre a mesma área.
    pub body: PixmapRef<'a>,
    /// Tamanho do nível em pixels físicos.
    pub size: (u32, u32),
    pub origin: (i32, i32),
}

impl std::fmt::Debug for FusionLevel<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FusionLevel")
            .field("size", &self.size)
            .field("body", &(self.body.width(), self.body.height()))
            .field("backdrop", &self.backdrop.is_some())
            .field("origin", &self.origin)
            .finish()
    }
}

/// Versões desfocadas das formas de um nível, em meia resolução, calculadas na primeira vez
/// que a fusão pede cada degrau. O nível anterior fica parado na fusão; do novo vale o primeiro
/// quadro (o desfoque dele só diminui, e o foco que muda por baixo some no desfoque). Cada
/// fusão começa com [`FusionBlur::clear`].
#[derive(Debug, Default)]
pub struct FusionBlur {
    /// O nível em meia resolução (média de 2×2), base dos degraus.
    half: Option<tiny_skia::Pixmap>,
    steps: [Option<tiny_skia::Pixmap>; BLUR_STEPS],
    /// Linha e colunas de trabalho do desfoque.
    work: Vec<u32>,
}

impl FusionBlur {
    /// Esquece os degraus (outra fusão, ou o fim dela): a memória é solta.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Se há algum degrau guardado.
    pub fn is_empty(&self) -> bool {
        self.half.is_none() && self.steps.iter().all(Option::is_none)
    }

    /// As formas `sharp` com o desfoque `amount` (0 a 1 de [`FUSION_BLUR_PX`] vezes `scale`, a
    /// escala da tela): o próprio `sharp` sem desfoque, ou o degrau mais próximo, em meia
    /// resolução. `None` se faltou memória (fica nítido).
    pub fn body<'a>(&'a mut self, sharp: PixmapRef<'a>, amount: f32, scale: f32) -> PixmapRef<'a> {
        let step = (amount.clamp(0.0, 1.0) * BLUR_STEPS as f32).round() as usize;
        if step == 0 {
            return sharp;
        }
        let k = step - 1;
        if self.steps[k].is_none() {
            if self.half.is_none() {
                self.half = downsample(sharp);
            }
            let Some(half) = self.half.as_ref() else {
                return sharp;
            };
            let mut blurred = half.clone();
            // Desvio do degrau em px da meia resolução (o `blur()` do CSS é gaussiano com esse
            // desvio); três caixas seguidas o aproximam.
            let sigma = FUSION_BLUR_PX * scale * step as f32 / BLUR_STEPS as f32 / 2.0;
            for radius in box_radii(sigma) {
                box_blur(&mut blurred, radius, &mut self.work);
            }
            self.steps[k] = Some(blurred);
        }
        match self.steps[k].as_ref() {
            Some(p) => p.as_ref(),
            None => sharp,
        }
    }
}

/// Raios das três caixas seguidas que dão o desvio `sigma`: larguras ímpares `wl` e `wl + 2`,
/// na mistura cuja variância soma `σ²` (a de uma caixa de largura `w` é `(w² − 1)/12`).
fn box_radii(sigma: f32) -> [usize; 3] {
    let n = 3.0;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = ideal.floor().max(1.0);
    if wl % 2.0 == 0.0 {
        wl -= 1.0;
    }
    let m = ((12.0 * sigma * sigma - n * wl * wl - 4.0 * n * wl - 3.0 * n) / (-4.0 * wl - 4.0))
        .round()
        .clamp(0.0, n) as usize;
    let (rl, ru) = ((wl as usize - 1) / 2, (wl as usize).div_ceil(2));
    std::array::from_fn(|i| if i < m { rl } else { ru })
}

/// `p` em meia resolução: cada pixel, a média de 2×2 (com as bordas ímpares repetidas).
fn downsample(p: PixmapRef) -> Option<tiny_skia::Pixmap> {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
    let mut out = tiny_skia::Pixmap::new(hw as u32, hh as u32)?;
    let src = p.data().as_chunks::<4>().0;
    let at = |x: usize, y: usize| src[y.min(h - 1) * w + x.min(w - 1)];
    for (i, px) in out.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i % hw * 2, i / hw * 2);
        let q = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
        for c in 0..4 {
            let sum: u32 = q.iter().map(|v| u32::from(v[c])).sum();
            px[c] = ((sum + 2) / 4) as u8;
        }
    }
    Some(out)
}

/// Média móvel de largura `2r + 1` nas linhas e depois nas colunas, com bordas transparentes
/// (o desfoque espalha as formas para fora, como no CSS). Em premultiplicado, os canais seguem
/// válidos (média de pixels válidos).
fn box_blur(p: &mut tiny_skia::Pixmap, r: usize, work: &mut Vec<u32>) {
    if r == 0 {
        return;
    }
    let (w, h) = (p.width() as usize, p.height() as usize);
    let data = p.data_mut();
    let n = 2 * r + 1;
    let div = n as u32;
    let mut pass = |len: usize, count: usize, index: &dyn Fn(usize, usize) -> usize| {
        work.clear();
        work.resize(len * 4, 0);
        for line in 0..count {
            for i in 0..len {
                let j = index(line, i) * 4;
                for c in 0..4 {
                    work[i * 4 + c] = u32::from(data[j + c]);
                }
            }
            let mut sum = [0u32; 4];
            // Janela centrada em `i`: de `i − r` a `i + r`, fora da linha vale 0.
            for i in 0..r.min(len) {
                for c in 0..4 {
                    sum[c] += work[i * 4 + c];
                }
            }
            for i in 0..len {
                if i + r < len {
                    for c in 0..4 {
                        sum[c] += work[(i + r) * 4 + c];
                    }
                }
                let j = index(line, i) * 4;
                for c in 0..4 {
                    data[j + c] = ((sum[c] + div / 2) / div) as u8;
                }
                if i >= r {
                    for c in 0..4 {
                        sum[c] -= work[(i - r) * 4 + c];
                    }
                }
            }
        }
    };
    pass(w, h, &|y, x| y * w + x);
    pass(h, w, &|x, y| y * w + x);
}

/// Tabelas e linhas da fusão, reaproveitadas entre quadros.
#[derive(Debug, Default)]
pub struct FusionScratch {
    from: LevelScratch,
    to: LevelScratch,
}

/// De um nível: por coluna do destino, a posição na linha interpolada e o peso da coluna da
/// direita; e a linha da fonte já interpolada na vertical, com bordas transparentes.
#[derive(Debug, Default)]
struct LevelScratch {
    cols: Vec<(usize, u32)>,
    line: Vec<u32>,
}

/// Desenha em `dst` o quadro `look` da fusão do nível `from` (de outro tema) para `to`, como
/// as camadas do canvas: o fundo antigo e, por cima, o novo com o peso
/// [`FusionLook::backdrop_mix`] (sem escala); depois as formas antigas, escaladas e com
/// opacidade `1 − mix`; e por cima as novas, com opacidade `mix`. `dst` é sobrescrito inteiro.
/// O desfoque já vem nos corpos ([`FusionBlur::body`]).
///
/// Uma passada por linha, sem camadas: as formas de cada nível são amostradas em bilinear
/// separável (a linha da fonte interpolada na vertical, depois um passo na horizontal por pixel)
/// e tudo é composto ali. O `draw_pixmap` do tiny-skia com escala custava mais que o resto do
/// quadro.
pub fn compose_fusion(
    dst: &mut PixmapMut,
    from: FusionLevel,
    to: FusionLevel,
    look: &FusionLook,
    scratch: &mut FusionScratch,
) {
    let width = dst.width() as usize;
    let m = weight(look.mix);
    let bm = weight(look.backdrop_mix);
    // Um lado sem peso nem é amostrado.
    let mut a = (m < 256).then(|| Sampler::new(from, look.out_scale, width, &mut scratch.from));
    let mut b = (m > 0).then(|| Sampler::new(to, look.in_scale, width, &mut scratch.to));
    let backdrops = [
        Backdrop::new(from.backdrop, from.origin, bm < 256),
        Backdrop::new(to.backdrop, to.origin, bm > 0),
    ];
    for (y, row) in dst.data_mut().chunks_exact_mut(width * 4).enumerate() {
        let row = row.as_chunks_mut::<4>().0;
        row.fill([0; 4]);
        // Fundo: o antigo com `1 − backdrop_mix` e o novo com `backdrop_mix`, sem escala,
        // somados (cada parcela arredonda para baixo: a soma não passa de 255).
        if let Some((x0, src)) = backdrops[0].row(y, width) {
            for (px, s) in row[x0..].iter_mut().zip(src) {
                *px = lerp_px(u32::from_le_bytes(*s), 0, bm).to_le_bytes();
            }
        }
        if let Some((x0, src)) = backdrops[1].row(y, width) {
            for (px, s) in row[x0..].iter_mut().zip(src) {
                let add = lerp_px(0, u32::from_le_bytes(*s), bm);
                *px = (u32::from_le_bytes(*px) + add).to_le_bytes();
            }
        }
        // Formas antigas com `1 − mix`, depois as novas com `mix`, por cima do fundo; cada lado
        // só nas colunas que ele cobre.
        if let Some(la) = a.as_mut().and_then(|s| s.line(y)) {
            let (x0, x1) = la.span;
            for (px, &(p, fx)) in row[x0..x1].iter_mut().zip(&la.cols[x0..x1]) {
                let s = lerp_px(la.at(p, fx), 0, m);
                *px = over(s, u32::from_le_bytes(*px)).to_le_bytes();
            }
        }
        if let Some(lb) = b.as_mut().and_then(|s| s.line(y)) {
            let (x0, x1) = lb.span;
            for (px, &(p, fx)) in row[x0..x1].iter_mut().zip(&lb.cols[x0..x1]) {
                let s = lerp_px(0, lb.at(p, fx), m);
                *px = over(s, u32::from_le_bytes(*px)).to_le_bytes();
            }
        }
    }
}

/// Peso de 0 a 1 em 0..=256.
fn weight(v: f32) -> u32 {
    (v.clamp(0.0, 1.0) * 256.0).round() as u32
}

/// `p·(256−w) + q·w`, dividido por 256, nos quatro canais de uma vez (dois por metade da
/// palavra). Com `w` em 0..=256 nenhum canal transborda para o vizinho.
#[inline]
fn lerp_px(p: u32, q: u32, w: u32) -> u32 {
    const LANES: u32 = 0x00ff_00ff;
    let v = 256 - w;
    let rb = (((p & LANES) * v + (q & LANES) * w) >> 8) & LANES;
    let ga = ((((p >> 8) & LANES) * v + ((q >> 8) & LANES) * w) >> 8) & LANES;
    rb | (ga << 8)
}

/// `s` por cima de `d` (premultiplicados, alfa no byte de cima): `s + d·(1 − αs)`. O resto da
/// divisão é sempre para baixo, então nenhum canal passa de 255.
#[inline]
fn over(s: u32, d: u32) -> u32 {
    let a = s >> 24;
    if a == 0 {
        return d;
    }
    s + lerp_px(d, 0, a + (a >> 7))
}

/// O fundo de um nível, sem escala: só deslocado para a origem dele.
struct Backdrop<'a> {
    data: &'a [u8],
    w: usize,
    h: usize,
    origin: (i32, i32),
}

impl<'a> Backdrop<'a> {
    fn new(p: Option<PixmapRef<'a>>, origin: (i32, i32), used: bool) -> Option<Self> {
        let p = p.filter(|_| used)?;
        Some(Self {
            data: p.data(),
            w: p.width() as usize,
            h: p.height() as usize,
            origin,
        })
    }
}

trait BackdropRows<'a> {
    /// A parte da linha `y` do destino (de largura `width`) que o fundo cobre: a primeira
    /// coluna do destino e os pixels da fonte a partir dali.
    fn row(&self, y: usize, width: usize) -> Option<(usize, &'a [[u8; 4]])>;
}

impl<'a> BackdropRows<'a> for Option<Backdrop<'a>> {
    fn row(&self, y: usize, width: usize) -> Option<(usize, &'a [[u8; 4]])> {
        let b = self.as_ref()?;
        let sy = usize::try_from(y as i64 - i64::from(b.origin.1)).ok()?;
        if sy >= b.h {
            return None;
        }
        let line = b.data[sy * b.w * 4..(sy + 1) * b.w * 4].as_chunks::<4>().0;
        // Colunas da fonte que caem dentro do destino.
        let left = i64::from(b.origin.0);
        let skip = usize::try_from(-left).unwrap_or(0).min(b.w);
        let x0 = usize::try_from(left).unwrap_or(0);
        if x0 >= width {
            return None;
        }
        let len = (b.w - skip).min(width - x0);
        Some((x0, &line[skip..skip + len]))
    }
}

/// Amostragem bilinear das formas de um nível escaladas em volta do centro dele.
struct Sampler<'a> {
    data: &'a [u8],
    w: usize,
    h: i32,
    cols: &'a [(usize, u32)],
    /// Colunas do destino que caem no nível (as outras ficam transparentes).
    span: (usize, usize),
    /// `w + 3` posições: a 0 é a coluna −1 (transparente), `1..=w` a fonte, e as duas do fim,
    /// transparentes (também para colunas fora da fonte).
    line: &'a mut [u32],
    /// Linha do destino → linha da fonte: `y·inv + base_y`, em px da fonte.
    inv_y: f32,
    base_y: f32,
}

/// Uma linha já interpolada na vertical, pronta para a horizontal.
struct Line<'s> {
    line: &'s [u32],
    cols: &'s [(usize, u32)],
    span: (usize, usize),
}

impl Line<'_> {
    #[inline]
    fn at(&self, p: usize, fx: u32) -> u32 {
        match (self.line.get(p), self.line.get(p + 1)) {
            (Some(&l), Some(&r)) => lerp_px(l, r, fx),
            _ => 0,
        }
    }
}

impl<'a> Sampler<'a> {
    fn new(
        level: FusionLevel<'a>,
        k: f32,
        dst_width: usize,
        scratch: &'a mut LevelScratch,
    ) -> Self {
        let body = level.body;
        let (bw, bh) = (body.width() as f32, body.height() as f32);
        let (sw, sh) = (level.size.0.max(1) as f32, level.size.1.max(1) as f32);
        let w = body.width() as usize;
        let k = if k.is_finite() && k > 0.01 { k } else { 1.0 };
        // Destino → fonte: desfaz a escala `k` em volta do centro do nível e passa para os px
        // do corpo (menor, se reduzido).
        let (fx, fy) = (bw / sw, bh / sh);
        let at = |d: f32, origin: i32, size: f32, texel: f32, len: f32| {
            let c = origin as f32 + size / 2.0;
            (d + 0.5 - c) / k * texel + len / 2.0 - 0.5
        };
        let outside = w + 1;
        scratch.cols.clear();
        scratch.cols.extend((0..dst_width).map(|x| {
            let sx = at(x as f32, level.origin.0, sw, fx, bw);
            let x0 = sx.floor();
            // Coluna −1 a w−1: a da esquerda e a da direita existem na linha (com as bordas).
            if x0 >= -1.0 && x0 < bw {
                ((x0 + 1.0) as usize, ((sx - x0) * 256.0).round() as u32)
            } else {
                (outside, 0)
            }
        }));
        let first = scratch.cols.iter().position(|&(p, _)| p != outside);
        let last = scratch.cols.iter().rposition(|&(p, _)| p != outside);
        let span = match (first, last) {
            (Some(a), Some(b)) => (a, b + 1),
            _ => (0, 0),
        };
        scratch.line.clear();
        scratch.line.resize(w + 3, 0);
        Self {
            data: body.data(),
            w,
            h: body.height() as i32,
            cols: &scratch.cols,
            span,
            line: &mut scratch.line,
            inv_y: fy / k,
            base_y: at(0.0, level.origin.1, sh, fy, bh),
        }
    }

    /// A linha `y` do destino, interpolada na vertical (`None`: fora do nível).
    fn line(&mut self, y: usize) -> Option<Line<'_>> {
        let sy = self.base_y + y as f32 * self.inv_y;
        let y0 = sy.floor();
        if !(y0 >= -1.0 && y0 < self.h as f32) {
            return None;
        }
        let fy = ((sy - y0) * 256.0).round() as u32;
        let y0 = y0 as i32;
        let stride = self.w * 4;
        let row = |y: i32| -> Option<&[u8]> {
            (y >= 0 && y < self.h)
                .then(|| &self.data[y as usize * stride..(y as usize + 1) * stride])
        };
        let (top, bottom) = (row(y0), row(y0 + 1));
        let out = &mut self.line[1..=self.w];
        match (top, bottom) {
            (Some(t), Some(b)) => {
                for ((o, t), b) in out
                    .iter_mut()
                    .zip(t.as_chunks::<4>().0)
                    .zip(b.as_chunks::<4>().0)
                {
                    *o = lerp_px(u32::from_le_bytes(*t), u32::from_le_bytes(*b), fy);
                }
            }
            (Some(t), None) => {
                for (o, t) in out.iter_mut().zip(t.as_chunks::<4>().0) {
                    *o = lerp_px(u32::from_le_bytes(*t), 0, fy);
                }
            }
            (None, Some(b)) => {
                for (o, b) in out.iter_mut().zip(b.as_chunks::<4>().0) {
                    *o = lerp_px(0, u32::from_le_bytes(*b), fy);
                }
            }
            (None, None) => out.fill(0),
        }
        Some(Line {
            line: self.line,
            cols: self.cols,
            span: self.span,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Texto

/// Fonte pronta para desenhar: o índice em `FACES` identifica os glifos no cache.
#[derive(Clone)]
pub(crate) struct Face {
    id: usize,
    font: Arc<fontdue::Font>,
}

impl std::fmt::Debug for Face {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(FACES.get(self.id).map_or("?", |face| face.family))
    }
}

impl Face {
    #[cfg(test)]
    pub(crate) fn family(&self) -> &'static str {
        FACES.get(self.id).map_or("", |face| face.family)
    }
}

/// A fonte padrão (Fira Sans), lida uma vez e mantida: rótulos, pílulas e janela do tema padrão.
pub(crate) fn default_face() -> Option<Face> {
    static FONT: OnceLock<Option<Arc<fontdue::Font>>> = OnceLock::new();
    FONT.get_or_init(|| {
        fontdue::Font::from_bytes(FONT_BYTES, fontdue::FontSettings::default())
            .ok()
            .map(Arc::new)
    })
    .clone()
    .map(|font| Face { id: 0, font })
}

/// Glifo rasterizado, reutilizado entre quadros.
pub(crate) struct Glyph {
    pub(crate) metrics: fontdue::Metrics,
    mask: Vec<u8>,
}
/// Limite do cache: com rótulos e escalas normais fica muito abaixo; ao passar, recomeça.
const GLYPH_CACHE_MAX: usize = 1024;
thread_local! {
    /// Chave: (fonte, caractere, tamanho).
    static GLYPHS: RefCell<HashMap<(usize, char, u32), Rc<Glyph>>> = RefCell::new(HashMap::new());
}
pub(crate) fn glyph(face: &Face, c: char, size: f32) -> Rc<Glyph> {
    GLYPHS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = (face.id, c, size.to_bits());
        if let Some(glyph) = cache.get(&key) {
            return Rc::clone(glyph);
        }
        if cache.len() >= GLYPH_CACHE_MAX {
            cache.clear();
        }
        let (metrics, mask) = face.font.rasterize(c, size);
        let glyph = Rc::new(Glyph { metrics, mask });
        cache.insert(key, Rc::clone(&glyph));
        glyph
    })
}
pub(crate) fn text_width(face: &Face, text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| glyph(face, c, size).metrics.advance_width)
        .sum()
}

/// Desenha uma linha de texto já cortada, com a linha de base em `baseline`, numa cor
/// opaca `rgb` misturada por cobertura × `alpha` (pixmap RGBA pré-multiplicado).
#[allow(clippy::too_many_arguments)] // Posição, tamanho, cor e opacidade são independentes.
pub(crate) fn blit_line(
    pix: &mut PixmapMut,
    face: &Face,
    line: &str,
    mut x: f32,
    baseline: f32,
    size: f32,
    rgb: [u8; 3],
    alpha: f32,
) {
    for c in line.chars() {
        let glyph = glyph(face, c, size);
        let (m, mask) = (&glyph.metrics, &glyph.mask);
        let left = x + m.xmin as f32;
        let top = baseline - m.height as f32 - m.ymin as f32;
        for y in 0..m.height {
            for col in 0..m.width {
                let px = left as i32 + col as i32;
                let py = top as i32 + y as i32;
                if px < 0 || py < 0 || px >= pix.width() as i32 || py >= pix.height() as i32 {
                    continue;
                }
                let a = mask[y * m.width + col] as f32 / 255.0 * alpha;
                let idx = (py as usize * pix.width() as usize + px as usize) * 4;
                let data = pix.data_mut();
                for (channel, value) in data[idx..idx + 3].iter_mut().zip(rgb) {
                    *channel = (value as f32 * a + *channel as f32 * (1.0 - a)).round() as u8;
                }
                data[idx + 3] = (255.0 * a + data[idx + 3] as f32 * (1.0 - a)).round() as u8;
            }
        }
        x += m.advance_width;
    }
}

/// Corta `text` para caber em `max_width`, terminando em "…" quando corta.
pub(crate) fn fit_line(face: &Face, text: &str, size: f32, max_width: f32) -> String {
    if text_width(face, text, size) <= max_width {
        return text.to_owned();
    }
    let ellipsis = glyph(face, '…', size).metrics.advance_width;
    let mut width = 0.0;
    let mut out = String::new();
    for c in text.chars() {
        let advance = glyph(face, c, size).metrics.advance_width;
        if width + advance + ellipsis > max_width {
            break;
        }
        width += advance;
        out.push(c);
    }
    out.push('…');
    out
}

/// Desenha `text` numa linha com a fonte `face` (ver [`draw_text`]).
#[allow(clippy::too_many_arguments)] // Mesmo motivo de `blit_line`.
pub(crate) fn draw_text_face(
    pix: &mut PixmapMut,
    face: &Face,
    text: &str,
    x: f32,
    baseline: f32,
    size: f32,
    rgb: [u8; 3],
    alpha: f32,
    max_width: f32,
) -> f32 {
    let line = fit_line(face, text, size, max_width);
    blit_line(pix, face, &line, x, baseline, size, rgb, alpha);
    text_width(face, &line, size)
}

/// Largura, em pixels, de `text` na fonte padrão com `size` px (0 sem fonte).
pub fn text_width_px(text: &str, size: f32) -> f32 {
    default_face().map_or(0.0, |face| text_width(&face, text, size))
}

/// Desenha `text` numa linha, a partir de `x`, com a linha de base em `baseline`, na cor opaca
/// `rgb` com opacidade `alpha`, na fonte padrão. O que passar de `max_width` é cortado e termina
/// em "…". Caracteres fora do subconjunto Latin-1 da fonte saem como o glifo vazio dela. Devolve
/// a largura desenhada. Com tema: [`Skin::window_text`].
#[allow(clippy::too_many_arguments)] // Mesmo motivo de `blit_line`.
pub fn draw_text(
    pix: &mut PixmapMut,
    text: &str,
    x: f32,
    baseline: f32,
    size: f32,
    rgb: [u8; 3],
    alpha: f32,
    max_width: f32,
) -> f32 {
    let Some(face) = default_face() else {
        return 0.0;
    };
    draw_text_face(pix, &face, text, x, baseline, size, rgb, alpha, max_width)
}

/// Desenha um ícone pré-multiplicado com centro em `(cx, cy)`.
pub(crate) fn draw_icon(
    pix: &mut PixmapMut,
    icon: &RadialIcon,
    cx: f32,
    cy: f32,
    alpha: f32,
    transform: Transform,
) {
    let Some(source) = PixmapRef::from_bytes(&icon.rgba, icon.width, icon.height) else {
        return;
    };
    let paint = PixmapPaint {
        opacity: alpha.clamp(0.0, 1.0),
        ..PixmapPaint::default()
    };
    let x = (cx - icon.width as f32 / 2.0).round() as i32;
    let y = (cy - icon.height as f32 / 2.0).round() as i32;
    pix.draw_pixmap(x, y, source, &paint, transform, None);
}

// ============================================================ pílulas

/// Altura lógica (escala 1) da pílula de trabalho em andamento.
pub const PILL_HEIGHT: f32 = 36.0;
/// Largura máxima do rótulo da pílula, em pixels lógicos; o resto vira "…".
pub const PILL_MAX_TEXT: f32 = 260.0;
/// Largura máxima do aviso de falha na pílula (frase curta, mais longa que o rótulo).
pub const PILL_NOTICE_MAX_TEXT: f32 = 460.0;
/// Margem horizontal da pílula, antes do indicador e depois do rótulo.
pub(crate) const PILL_PAD: f32 = 12.0;
/// Raio do arco girando (e do círculo dos avisos), no centro do círculo à esquerda.
pub(crate) const PILL_SPIN_RADIUS: f32 = 8.0;

/// Tamanho lógico (escala 1), em pixels inteiros, da pílula do tema padrão com `label`. O pixmap
/// passado a [`render_pill`] deve ter este tamanho vezes a escala, arredondado para cima.
pub fn pill_size(label: &str) -> (u32, u32) {
    with_default_skin(|skin| skin.pill_size(label))
}

/// Como [`pill_size`], para o aviso ([`render_pill_notice`], [`render_pill_info`]).
pub fn pill_notice_size(label: &str) -> (u32, u32) {
    with_default_skin(|skin| skin.pill_notice_size(label))
}

/// Aviso de falha na pílula do tema padrão, ocupando o `pix` inteiro (tamanho de
/// [`pill_notice_size`]): fundo escuro com tom âmbar, um círculo âmbar com "!" e o texto (frase
/// fixa, nunca conteúdo) em âmbar claro.
pub fn render_pill_notice(pix: &mut PixmapMut, label: &str, scale: f32) {
    with_default_skin(|skin| skin.render_pill_notice(pix, label, scale));
}

/// Aviso informativo na pílula do tema padrão (um resultado curto, como a contagem): um círculo
/// azul com "i" e o texto claro. O texto é montado pelo chamador só com números e frases fixas.
pub fn render_pill_info(pix: &mut PixmapMut, label: &str, scale: f32) {
    with_default_skin(|skin| skin.render_pill_info(pix, label, scale));
}

/// Resultado do conta-gotas na pílula do tema padrão, do tamanho do aviso: uma amostra circular
/// da cor `rgb`, contornada por um anel claro, e o texto (o código copiado) ao lado.
pub fn render_pill_color(pix: &mut PixmapMut, label: &str, rgb: [u8; 3], scale: f32) {
    with_default_skin(|skin| skin.render_pill_color(pix, label, rgb, scale));
}

/// Pílula de trabalho do tema padrão ocupando o `pix` inteiro: fundo arredondado, um arco
/// girando à esquerda e o rótulo. `phase` é a posição do arco em voltas (só a parte fracionária
/// conta); `scale` é a escala fracionária da saída.
pub fn render_pill(pix: &mut PixmapMut, label: &str, scale: f32, phase: f32) {
    with_default_skin(|skin| skin.render_pill(pix, label, scale, phase));
}

/// Tamanho lógico (escala 1) da pílula de gravação: só as barras, sem rótulo.
pub fn pill_recording_size() -> (u32, u32) {
    with_default_skin(Skin::pill_recording_size)
}

/// Pílula de gravação do tema padrão (o ditado ouvindo), do tamanho de [`pill_recording_size`]:
/// barras que sobem e descem como um medidor de áudio, sem texto, numa animação de espera
/// periódica em `phase` (ciclos).
pub fn render_pill_recording(pix: &mut PixmapMut, scale: f32, phase: f32) {
    render_pill_recording_level(pix, scale, phase, None);
}

/// Barras com nível suavizado opcional; sem nível, conserva a animação de espera.
pub fn render_pill_recording_level(
    pix: &mut PixmapMut,
    scale: f32,
    phase: f32,
    level: Option<f32>,
) {
    with_default_skin(|skin| skin.render_pill_recording(pix, scale, phase, level));
}

// ---------------------------------------------------------------------------------------------
// Temas prontos e fontes dos temas

/// Catálogo com o tema padrão e os temas prontos embutidos, para quem integra acrescentar os do
/// usuário. Um tema pronto que não lê é bug do ToolBox (coberto por teste): fica de fora, sem
/// derrubar ninguém.
pub fn builtin_catalog() -> toolbox_core::theme::ThemeCatalog {
    let mut catalog = toolbox_core::theme::ThemeCatalog::new();
    for (name, source) in BUILTIN_THEMES {
        let _ = catalog.add_builtin(name, source);
    }
    catalog
}

/// Temas prontos, traduzidos dos estilos do canvas: pares (nome do arquivo sem `.toml`,
/// conteúdo). Todos herdam do tema padrão `toolbox`, que mora no `toolbox-core`; quem integra
/// entrega cada par a `ThemeCatalog::add_builtin`.
pub const BUILTIN_THEMES: &[(&str, &str)] = &[
    ("bauhaus", include_str!("../themes/bauhaus.toml")),
    ("bege", include_str!("../themes/bege.toml")),
    ("blocos", include_str!("../themes/blocos.toml")),
    ("comando", include_str!("../themes/comando.toml")),
    ("cyberpunk", include_str!("../themes/cyberpunk.toml")),
    ("fosforo", include_str!("../themes/fosforo.toml")),
    ("jellykit", include_str!("../themes/jellykit.toml")),
    ("memphis", include_str!("../themes/memphis.toml")),
    ("noturno", include_str!("../themes/noturno.toml")),
    ("pixel", include_str!("../themes/pixel.toml")),
];

/// Face de fonte embutida: a família como os temas a citam, o peso CSS e o arquivo.
struct EmbeddedFace {
    family: &'static str,
    weight: u16,
    bytes: &'static [u8],
}

/// Faces embutidas no binário. `include_bytes!` só as põe na seção de dados (páginas que o SO
/// nem carrega enquanto ninguém as lê); interpretá-las é com [`theme_font`], sob demanda.
/// Origem, pesos e licenças em `fonts/README.md`.
const FACES: &[EmbeddedFace] = &[
    EmbeddedFace {
        family: "Fira Sans",
        weight: 400,
        bytes: FONT_BYTES,
    },
    EmbeddedFace {
        family: "DM Sans",
        weight: 500,
        bytes: include_bytes!("../fonts/dm-sans/DMSans-latin1.ttf"),
    },
    EmbeddedFace {
        family: "DM Mono",
        weight: 500,
        bytes: include_bytes!("../fonts/dm-mono/DMMono-Medium-latin1.ttf"),
    },
    EmbeddedFace {
        family: "Inter",
        weight: 500,
        bytes: include_bytes!("../fonts/inter/Inter-latin1.ttf"),
    },
    EmbeddedFace {
        family: "JetBrains Mono",
        weight: 500,
        bytes: include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-latin1.ttf"),
    },
    EmbeddedFace {
        family: "ToolBox Terminal",
        weight: 400,
        bytes: include_bytes!("../fonts/ibm-plex-mono/ToolBoxTerminal-latin1.ttf"),
    },
    EmbeddedFace {
        family: "ToolBox Console",
        weight: 600,
        bytes: include_bytes!("../fonts/ibm-plex-sans/ToolBoxConsole-latin1.ttf"),
    },
    EmbeddedFace {
        family: "Jost",
        weight: 700,
        bytes: include_bytes!("../fonts/jost/Jost-latin1.ttf"),
    },
    EmbeddedFace {
        family: "ToolBox Arcade",
        weight: 400,
        bytes: include_bytes!("../fonts/press-start-2p/ToolBoxArcade-latin1.ttf"),
    },
    EmbeddedFace {
        family: "Rubik",
        weight: 800,
        bytes: include_bytes!("../fonts/rubik/Rubik-latin1.ttf"),
    },
    EmbeddedFace {
        family: "Rajdhani",
        weight: 700,
        bytes: include_bytes!("../fonts/rajdhani/Rajdhani-Bold-latin1.ttf"),
    },
    EmbeddedFace {
        family: "Sora",
        // Arquivo variável: o rasterizador usa a instância padrão (400).
        weight: 400,
        bytes: include_bytes!("../fonts/sora/Sora-latin1.ttf"),
    },
    EmbeddedFace {
        family: "Nunito",
        weight: 800,
        bytes: include_bytes!("../fonts/nunito/Nunito-latin1.ttf"),
    },
    EmbeddedFace {
        family: "ToolBox Blocks",
        weight: 400,
        bytes: include_bytes!("../fonts/titan-one/ToolBoxBlocks-latin1.ttf"),
    },
    EmbeddedFace {
        family: "VT323",
        weight: 400,
        bytes: include_bytes!("../fonts/vt323/VT323-Regular-latin1.ttf"),
    },
];

/// Famílias embutidas, na ordem do registro (a janela de configurações lista estas).
pub fn embedded_font_families() -> impl Iterator<Item = &'static str> {
    FACES.iter().map(|face| face.family)
}

/// Face da família `family` (sem diferenciar maiúsculas) com o peso mais próximo de `weight`.
fn face_index(family: &str, weight: u16) -> Option<usize> {
    let family = family.trim();
    FACES
        .iter()
        .enumerate()
        .filter(|(_, face)| face.family.eq_ignore_ascii_case(family))
        .min_by_key(|(_, face)| face.weight.abs_diff(weight))
        .map(|(index, _)| index)
}

/// Fonte monoespaçada embutida, para trechos de texto nas janelas. Quem a pede a guarda
/// enquanto usa (o cache não a segura).
#[derive(Debug)]
pub struct MonoFace(Face);

impl MonoFace {
    pub fn load() -> Option<Self> {
        face_for("JetBrains Mono", 400).map(Self)
    }

    /// Como [`draw_text`], nesta fonte.
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `draw_text`.
    pub fn draw(
        &self,
        pix: &mut tiny_skia::PixmapMut,
        text: &str,
        x: f32,
        baseline: f32,
        size: f32,
        rgb: [u8; 3],
        alpha: f32,
        max_width: f32,
    ) -> f32 {
        draw_text_face(pix, &self.0, text, x, baseline, size, rgb, alpha, max_width)
    }
}

/// A fonte dos títulos das janelas: a família do tema no peso 600 (ou o mais próximo).
#[derive(Debug, Clone)]
pub struct HeadingFace(Face);

impl HeadingFace {
    pub fn load(family: &str) -> Option<Self> {
        face_for(family, 600).or_else(default_face).map(Self)
    }

    /// Como [`draw_text`], nesta fonte.
    #[allow(clippy::too_many_arguments)] // Mesmo motivo de `draw_text`.
    pub fn draw(
        &self,
        pix: &mut tiny_skia::PixmapMut,
        text: &str,
        x: f32,
        baseline: f32,
        size: f32,
        rgb: [u8; 3],
        alpha: f32,
        max_width: f32,
    ) -> f32 {
        draw_text_face(pix, &self.0, text, x, baseline, size, rgb, alpha, max_width)
    }
}

/// Fonte de um tema: a família `family` no peso embutido mais próximo de `weight`.
///
/// Carga sob demanda: o arquivo só é interpretado quando um tema o pede, e a fonte fica na
/// memória enquanto alguém segurar o `Arc` (o desenho do tema ativo). Trocar de tema e soltar
/// os `Arc` antigos libera a fonte anterior; pedir de novo a mesma família reaproveita a que
/// ainda está viva. `None` para família não embutida ou arquivo ilegível: quem desenha volta
/// para a fonte padrão.
pub fn theme_font(family: &str, weight: u16) -> Option<Arc<fontdue::Font>> {
    face_for(family, weight).map(|face| face.font)
}

/// Como [`theme_font`], com o índice da face para o cache de glifos. A face 0 (Fira Sans) é a
/// fonte padrão, que fica sempre carregada.
pub(crate) fn face_for(family: &str, weight: u16) -> Option<Face> {
    // Referências fracas: o cache não segura nenhuma fonte sozinho.
    static LOADED: Mutex<Vec<(usize, Weak<fontdue::Font>)>> = Mutex::new(Vec::new());
    let index = face_index(family, weight)?;
    if index == 0 {
        return default_face();
    }
    let face = FACES.get(index)?;
    // Um pânico com o cache travado não estraga os dados (só referências fracas): segue.
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    loaded.retain(|(_, weak)| weak.strong_count() > 0);
    if let Some(font) = loaded
        .iter()
        .find(|(loaded_index, _)| *loaded_index == index)
        .and_then(|(_, weak)| weak.upgrade())
    {
        return Some(Face { id: index, font });
    }
    let font =
        Arc::new(fontdue::Font::from_bytes(face.bytes, fontdue::FontSettings::default()).ok()?);
    loaded.push((index, Arc::downgrade(&font)));
    Some(Face { id: index, font })
}

// Fonte: subconjunto Latin-1 de Fira Sans Regular, renomeado ToolBox Labels.
// Origem: https://github.com/mozilla/Fira ; SIL Open Font License 1.1, em
// `fonts/fira-sans/OFL.txt`. 49832 bytes; embutido aqui para respeitar o escopo da Task 4.
const FONT_BYTES: &[u8] = &[
    0, 1, 0, 0, 0, 17, 1, 0, 0, 4, 0, 16, 71, 68, 69, 70, 3, 165, 3, 249, 0, 0, 127, 244, 0, 0, 0,
    58, 71, 80, 79, 83, 254, 234, 251, 126, 0, 0, 128, 48, 0, 0, 60, 196, 71, 83, 85, 66, 247, 95,
    231, 25, 0, 0, 188, 244, 0, 0, 5, 178, 79, 83, 47, 50, 55, 254, 148, 87, 0, 0, 1, 152, 0, 0, 0,
    96, 99, 109, 97, 112, 46, 38, 77, 133, 0, 0, 6, 88, 0, 0, 1, 190, 99, 118, 116, 32, 54, 59, 23,
    199, 0, 0, 23, 32, 0, 0, 0, 232, 102, 112, 103, 109, 158, 54, 23, 214, 0, 0, 8, 24, 0, 0, 14,
    21, 103, 97, 115, 112, 0, 0, 0, 16, 0, 0, 127, 236, 0, 0, 0, 8, 103, 108, 121, 102, 92, 67,
    176, 20, 0, 0, 26, 60, 0, 0, 95, 84, 104, 101, 97, 100, 31, 116, 60, 89, 0, 0, 1, 28, 0, 0, 0,
    54, 104, 104, 101, 97, 5, 244, 3, 100, 0, 0, 1, 84, 0, 0, 0, 36, 104, 109, 116, 120, 2, 21, 31,
    191, 0, 0, 1, 248, 0, 0, 4, 94, 108, 111, 99, 97, 10, 38, 241, 59, 0, 0, 24, 8, 0, 0, 2, 50,
    109, 97, 120, 112, 2, 235, 15, 44, 0, 0, 1, 120, 0, 0, 0, 32, 110, 97, 109, 101, 223, 5, 248,
    234, 0, 0, 121, 144, 0, 0, 6, 60, 112, 111, 115, 116, 255, 184, 0, 50, 0, 0, 127, 204, 0, 0, 0,
    32, 112, 114, 101, 112, 49, 16, 224, 52, 0, 0, 22, 48, 0, 0, 0, 239, 0, 1, 0, 0, 0, 4, 77, 14,
    131, 153, 222, 91, 95, 15, 60, 245, 0, 7, 3, 232, 0, 0, 0, 0, 214, 213, 63, 172, 0, 0, 0, 0,
    231, 54, 107, 234, 254, 148, 255, 15, 3, 182, 3, 194, 0, 0, 0, 7, 0, 2, 0, 0, 0, 0, 0, 0, 0, 1,
    0, 0, 3, 167, 254, 247, 0, 0, 3, 252, 254, 148, 255, 89, 3, 182, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 1, 23, 0, 1, 0, 0, 1, 24, 0, 68, 0, 5, 0, 63, 0, 4, 0, 2, 0, 80, 0, 144, 0,
    141, 0, 0, 0, 233, 14, 21, 0, 3, 0, 2, 0, 4, 2, 46, 1, 144, 0, 5, 0, 0, 2, 138, 2, 88, 0, 0, 0,
    75, 2, 138, 2, 88, 0, 0, 1, 94, 0, 50, 1, 60, 0, 0, 2, 11, 5, 3, 5, 0, 0, 2, 0, 4, 0, 0, 0, 3,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 98, 66, 32, 32, 0, 192, 0, 32, 32, 38, 3, 167, 254, 247, 0,
    0, 3, 167, 1, 9, 0, 0, 0, 1, 0, 0, 0, 0, 2, 15, 2, 177, 0, 0, 0, 32, 0, 4, 2, 154, 0, 123, 1,
    9, 0, 0, 2, 61, 0, 6, 2, 61, 0, 6, 2, 61, 0, 6, 2, 61, 0, 6, 2, 61, 0, 6, 2, 61, 0, 6, 2, 61,
    0, 6, 2, 61, 0, 6, 3, 48, 255, 244, 2, 96, 0, 100, 2, 48, 0, 55, 2, 48, 0, 55, 2, 132, 0, 100,
    2, 144, 0, 20, 2, 23, 0, 100, 2, 23, 0, 100, 2, 23, 0, 100, 2, 23, 0, 100, 2, 23, 0, 100, 2,
    23, 0, 100, 1, 235, 0, 100, 2, 119, 0, 55, 2, 168, 0, 100, 1, 39, 0, 100, 1, 39, 0, 27, 1, 39,
    0, 94, 1, 39, 255, 236, 1, 39, 255, 240, 1, 39, 0, 17, 1, 49, 0, 5, 2, 77, 0, 100, 1, 242, 0,
    100, 1, 242, 0, 100, 3, 10, 0, 62, 2, 171, 0, 100, 2, 171, 0, 100, 2, 180, 0, 55, 2, 180, 0,
    55, 2, 180, 0, 55, 2, 180, 0, 55, 2, 180, 0, 55, 2, 180, 0, 55, 2, 180, 0, 55, 2, 180, 0, 55,
    2, 180, 0, 55, 2, 69, 0, 100, 2, 69, 0, 100, 2, 179, 0, 55, 2, 93, 0, 100, 2, 33, 0, 25, 2, 5,
    0, 15, 2, 150, 0, 90, 2, 150, 0, 90, 2, 150, 0, 90, 2, 150, 0, 90, 2, 150, 0, 90, 2, 150, 0,
    90, 2, 44, 0, 6, 3, 58, 0, 25, 2, 28, 0, 5, 2, 38, 0, 5, 2, 38, 0, 5, 2, 10, 0, 30, 2, 27, 0,
    40, 2, 27, 0, 40, 2, 27, 0, 40, 2, 27, 0, 40, 2, 27, 0, 40, 2, 27, 0, 40, 2, 27, 0, 40, 2, 27,
    0, 40, 3, 75, 0, 40, 2, 74, 0, 92, 1, 222, 0, 57, 1, 222, 0, 57, 2, 78, 0, 57, 2, 58, 0, 57, 2,
    32, 0, 57, 2, 32, 0, 57, 2, 32, 0, 57, 2, 32, 0, 57, 2, 32, 0, 57, 2, 32, 0, 57, 1, 79, 0, 10,
    1, 79, 0, 10, 2, 8, 0, 25, 2, 67, 0, 92, 1, 20, 0, 73, 1, 20, 0, 92, 1, 20, 0, 18, 1, 20, 0,
    85, 1, 20, 255, 228, 1, 20, 255, 231, 1, 20, 0, 73, 1, 20, 0, 28, 1, 21, 255, 247, 1, 21, 255,
    247, 1, 253, 0, 92, 1, 38, 0, 86, 1, 76, 0, 86, 3, 82, 0, 92, 2, 67, 0, 92, 2, 67, 0, 92, 2,
    72, 0, 57, 2, 72, 0, 57, 2, 72, 0, 57, 2, 72, 0, 57, 2, 72, 0, 57, 2, 72, 0, 57, 2, 72, 0, 57,
    2, 72, 0, 57, 2, 72, 0, 57, 2, 74, 0, 92, 2, 74, 0, 92, 2, 78, 0, 57, 1, 127, 0, 92, 1, 211, 0,
    25, 2, 78, 0, 92, 1, 105, 0, 9, 2, 63, 0, 86, 2, 63, 0, 86, 2, 63, 0, 86, 2, 63, 0, 86, 2, 63,
    0, 86, 2, 63, 0, 86, 1, 236, 0, 10, 2, 205, 0, 20, 1, 229, 0, 5, 1, 236, 0, 10, 1, 236, 0, 10,
    1, 236, 0, 10, 1, 176, 0, 25, 2, 98, 0, 10, 3, 89, 0, 10, 3, 89, 0, 10, 3, 114, 0, 10, 2, 98,
    0, 10, 2, 60, 0, 10, 2, 60, 0, 10, 2, 85, 0, 10, 1, 244, 0, 65, 1, 244, 0, 56, 2, 73, 0, 92, 2,
    46, 0, 55, 1, 177, 0, 35, 1, 239, 0, 25, 1, 243, 0, 15, 2, 20, 0, 40, 1, 245, 0, 26, 2, 21, 0,
    55, 1, 188, 0, 25, 2, 39, 0, 45, 2, 13, 0, 45, 1, 144, 0, 46, 1, 144, 0, 65, 1, 144, 0, 55, 1,
    144, 0, 52, 1, 144, 0, 42, 1, 144, 0, 52, 1, 144, 0, 49, 1, 144, 0, 67, 1, 144, 0, 42, 1, 144,
    0, 50, 1, 144, 0, 46, 1, 144, 0, 65, 1, 144, 0, 55, 1, 144, 0, 52, 1, 144, 0, 42, 1, 144, 0,
    52, 1, 144, 0, 49, 1, 144, 0, 67, 1, 144, 0, 42, 1, 144, 0, 50, 1, 144, 0, 65, 1, 144, 0, 55,
    1, 144, 0, 52, 0, 132, 255, 89, 3, 164, 0, 65, 3, 164, 0, 65, 3, 164, 0, 52, 0, 240, 0, 50, 0,
    240, 0, 38, 0, 240, 0, 50, 0, 240, 0, 38, 2, 226, 0, 50, 0, 241, 0, 51, 0, 241, 0, 51, 1, 203,
    0, 30, 1, 203, 0, 30, 0, 240, 0, 50, 1, 183, 0, 20, 2, 6, 0, 15, 2, 8, 0, 105, 2, 8, 0, 105, 1,
    68, 0, 40, 1, 68, 0, 40, 1, 66, 0, 25, 1, 66, 0, 45, 1, 66, 0, 65, 1, 66, 0, 50, 1, 147, 0, 60,
    1, 147, 0, 60, 2, 8, 0, 17, 2, 63, 0, 55, 2, 54, 0, 55, 1, 84, 0, 55, 1, 84, 0, 55, 1, 143, 0,
    60, 0, 219, 0, 60, 1, 139, 0, 115, 1, 139, 0, 115, 1, 139, 0, 115, 1, 139, 0, 115, 1, 9, 0, 0,
    1, 222, 0, 57, 2, 48, 0, 29, 2, 19, 0, 25, 2, 8, 0, 40, 2, 24, 0, 5, 1, 243, 0, 62, 1, 244, 0,
    62, 1, 244, 0, 72, 1, 244, 0, 62, 1, 244, 0, 62, 1, 244, 0, 50, 1, 244, 0, 50, 1, 244, 0, 62,
    1, 232, 0, 35, 1, 244, 0, 62, 2, 28, 0, 40, 2, 73, 0, 92, 3, 58, 0, 45, 3, 252, 0, 70, 2, 217,
    0, 81, 3, 130, 0, 40, 2, 222, 0, 90, 2, 21, 0, 70, 3, 42, 0, 92, 2, 129, 0, 67, 2, 11, 0, 55,
    1, 147, 0, 160, 1, 147, 0, 160, 1, 145, 0, 74, 1, 145, 0, 74, 3, 32, 0, 74, 3, 32, 0, 74, 0, 0,
    254, 157, 0, 0, 254, 157, 0, 0, 255, 97, 0, 0, 254, 242, 0, 0, 254, 242, 0, 0, 254, 242, 0, 0,
    254, 242, 0, 0, 255, 49, 0, 0, 255, 49, 0, 0, 255, 50, 0, 0, 255, 50, 0, 0, 254, 150, 0, 0,
    254, 150, 0, 0, 254, 254, 0, 0, 254, 254, 0, 0, 254, 148, 0, 0, 254, 148, 0, 0, 254, 209, 0, 0,
    255, 11, 1, 44, 0, 30, 1, 44, 0, 30, 0, 237, 0, 30, 0, 236, 0, 30, 0, 236, 0, 30, 1, 19, 0, 30,
    1, 19, 0, 30, 1, 129, 0, 30, 1, 129, 0, 30, 1, 44, 0, 30, 1, 44, 0, 30, 1, 77, 0, 30, 0, 30, 0,
    0, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 20, 0, 3, 0, 1, 0, 0, 0, 20, 0, 4, 1, 170, 0, 0, 0, 12, 0,
    8, 0, 2, 0, 4, 0, 47, 0, 57, 0, 126, 0, 255, 32, 38, 255, 255, 0, 0, 0, 32, 0, 48, 0, 58, 0,
    160, 32, 38, 255, 255, 0, 0, 0, 97, 0, 0, 0, 0, 224, 148, 0, 1, 0, 12, 0, 0, 0, 40, 0, 176, 0,
    0, 0, 0, 0, 1, 0, 187, 0, 209, 0, 193, 0, 218, 0, 233, 0, 235, 0, 210, 0, 196, 0, 197, 0, 192,
    0, 221, 0, 183, 0, 202, 0, 182, 0, 194, 0, 184, 0, 185, 0, 227, 0, 225, 0, 226, 0, 189, 0, 234,
    0, 2, 0, 11, 0, 12, 0, 14, 0, 16, 0, 22, 0, 23, 0, 24, 0, 25, 0, 31, 0, 32, 0, 33, 0, 35, 0,
    36, 0, 38, 0, 47, 0, 49, 0, 50, 0, 51, 0, 52, 0, 53, 0, 59, 0, 60, 0, 61, 0, 62, 0, 64, 0, 200,
    0, 195, 0, 201, 0, 231, 0, 204, 1, 20, 0, 65, 0, 74, 0, 75, 0, 77, 0, 79, 0, 85, 0, 87, 0, 88,
    0, 89, 0, 97, 0, 99, 0, 100, 0, 102, 0, 103, 0, 105, 0, 114, 0, 116, 0, 117, 0, 118, 0, 120, 0,
    121, 0, 127, 0, 128, 0, 129, 0, 130, 0, 133, 0, 198, 0, 242, 0, 199, 0, 229, 0, 215, 0, 188, 0,
    216, 0, 219, 0, 217, 0, 220, 0, 243, 0, 238, 1, 18, 0, 239, 0, 142, 0, 205, 0, 230, 0, 203, 0,
    240, 1, 22, 0, 241, 0, 228, 0, 176, 0, 177, 1, 11, 0, 232, 0, 237, 0, 191, 1, 16, 0, 175, 0,
    143, 0, 206, 0, 180, 0, 179, 0, 181, 0, 190, 0, 7, 0, 3, 0, 5, 0, 9, 0, 6, 0, 8, 0, 10, 0, 13,
    0, 21, 0, 17, 0, 19, 0, 20, 0, 30, 0, 26, 0, 28, 0, 29, 0, 15, 0, 37, 0, 44, 0, 39, 0, 42, 0,
    46, 0, 43, 0, 223, 0, 45, 0, 58, 0, 54, 0, 56, 0, 57, 0, 63, 0, 48, 0, 119, 0, 70, 0, 66, 0,
    68, 0, 72, 0, 69, 0, 71, 0, 73, 0, 76, 0, 84, 0, 80, 0, 82, 0, 83, 0, 96, 0, 91, 0, 93, 0, 94,
    0, 78, 0, 104, 0, 111, 0, 106, 0, 109, 0, 113, 0, 110, 0, 224, 0, 112, 0, 126, 0, 122, 0, 124,
    0, 125, 0, 131, 0, 115, 0, 132, 0, 0, 176, 0, 44, 32, 176, 0, 85, 88, 69, 89, 32, 32, 75, 184,
    0, 14, 81, 75, 176, 6, 83, 90, 88, 176, 52, 27, 176, 40, 89, 96, 102, 32, 138, 85, 88, 176, 2,
    37, 97, 185, 8, 0, 8, 0, 99, 99, 35, 98, 27, 33, 33, 176, 0, 89, 176, 0, 67, 35, 68, 178, 0, 1,
    0, 67, 96, 66, 45, 176, 1, 44, 176, 32, 96, 102, 45, 176, 2, 44, 35, 33, 35, 33, 45, 176, 3,
    44, 32, 100, 179, 3, 20, 21, 0, 66, 67, 176, 19, 67, 32, 96, 96, 66, 177, 2, 20, 67, 66, 177,
    37, 3, 67, 176, 2, 67, 84, 120, 32, 176, 12, 35, 176, 2, 67, 67, 97, 100, 176, 4, 80, 120, 178,
    2, 2, 2, 67, 96, 66, 176, 33, 101, 28, 33, 176, 2, 67, 67, 178, 14, 21, 1, 66, 28, 32, 176, 2,
    67, 35, 66, 178, 19, 1, 19, 67, 96, 66, 35, 176, 0, 80, 88, 101, 89, 178, 22, 1, 2, 67, 96, 66,
    45, 176, 4, 44, 176, 3, 43, 176, 21, 67, 88, 35, 33, 35, 33, 176, 22, 67, 67, 35, 176, 0, 80,
    88, 101, 89, 27, 32, 100, 32, 176, 192, 80, 176, 4, 38, 90, 178, 40, 1, 13, 67, 69, 99, 69,
    176, 6, 69, 88, 33, 176, 3, 37, 89, 82, 91, 88, 33, 35, 33, 27, 138, 88, 32, 176, 80, 80, 88,
    33, 176, 64, 89, 27, 32, 176, 56, 80, 88, 33, 176, 56, 89, 89, 32, 177, 1, 13, 67, 69, 99, 69,
    97, 100, 176, 40, 80, 88, 33, 177, 1, 13, 67, 69, 99, 69, 32, 176, 48, 80, 88, 33, 176, 48, 89,
    27, 32, 176, 192, 80, 88, 32, 102, 32, 138, 138, 97, 32, 176, 10, 80, 88, 96, 27, 32, 176, 32,
    80, 88, 33, 176, 10, 96, 27, 32, 176, 54, 80, 88, 33, 176, 54, 96, 27, 96, 89, 89, 89, 27, 176,
    2, 37, 176, 12, 67, 99, 176, 0, 82, 88, 176, 0, 75, 176, 10, 80, 88, 33, 176, 12, 67, 27, 75,
    176, 30, 80, 88, 33, 176, 30, 75, 97, 184, 16, 0, 99, 176, 12, 67, 99, 184, 5, 0, 98, 89, 89,
    100, 97, 89, 176, 1, 43, 89, 89, 35, 176, 0, 80, 88, 101, 89, 89, 32, 100, 176, 22, 67, 35, 66,
    89, 45, 176, 5, 44, 32, 69, 32, 176, 4, 37, 97, 100, 32, 176, 7, 67, 80, 88, 176, 7, 35, 66,
    176, 8, 35, 66, 27, 33, 33, 89, 176, 1, 96, 45, 176, 6, 44, 35, 33, 35, 33, 176, 3, 43, 32,
    100, 177, 7, 98, 66, 32, 176, 8, 35, 66, 176, 6, 69, 88, 27, 177, 1, 13, 67, 69, 99, 177, 1,
    13, 67, 176, 7, 96, 69, 99, 176, 5, 42, 33, 32, 176, 8, 67, 32, 138, 32, 138, 176, 1, 43, 177,
    48, 5, 37, 176, 4, 38, 81, 88, 96, 80, 27, 97, 82, 89, 88, 35, 89, 33, 89, 32, 176, 64, 83, 88,
    176, 1, 43, 27, 33, 176, 64, 89, 35, 176, 0, 80, 88, 101, 89, 45, 176, 7, 44, 176, 9, 67, 43,
    178, 0, 2, 0, 67, 96, 66, 45, 176, 8, 44, 176, 9, 35, 66, 35, 32, 176, 0, 35, 66, 97, 176, 2,
    98, 102, 176, 1, 99, 176, 1, 96, 176, 7, 42, 45, 176, 9, 44, 32, 32, 69, 32, 176, 14, 67, 99,
    184, 4, 0, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1, 99, 96, 68, 176, 1, 96, 45,
    176, 10, 44, 178, 9, 14, 0, 67, 69, 66, 42, 33, 178, 0, 1, 0, 67, 96, 66, 45, 176, 11, 44, 176,
    0, 67, 35, 68, 178, 0, 1, 0, 67, 96, 66, 45, 176, 12, 44, 32, 32, 69, 32, 176, 1, 43, 35, 176,
    0, 67, 176, 4, 37, 96, 32, 69, 138, 35, 97, 32, 100, 32, 176, 32, 80, 88, 33, 176, 0, 27, 176,
    48, 80, 88, 176, 32, 27, 176, 64, 89, 89, 35, 176, 0, 80, 88, 101, 89, 176, 3, 37, 35, 97, 68,
    68, 176, 1, 96, 45, 176, 13, 44, 32, 32, 69, 32, 176, 1, 43, 35, 176, 0, 67, 176, 4, 37, 96,
    32, 69, 138, 35, 97, 32, 100, 176, 36, 80, 88, 176, 0, 27, 176, 64, 89, 35, 176, 0, 80, 88,
    101, 89, 176, 3, 37, 35, 97, 68, 68, 176, 1, 96, 45, 176, 14, 44, 32, 176, 0, 35, 66, 179, 13,
    12, 0, 3, 69, 80, 88, 33, 27, 35, 33, 89, 42, 33, 45, 176, 15, 44, 177, 2, 2, 69, 176, 100, 97,
    68, 45, 176, 16, 44, 176, 1, 96, 32, 32, 176, 15, 67, 74, 176, 0, 80, 88, 32, 176, 15, 35, 66,
    89, 176, 16, 67, 74, 176, 0, 82, 88, 32, 176, 16, 35, 66, 89, 45, 176, 17, 44, 32, 176, 16, 98,
    102, 176, 1, 99, 32, 184, 4, 0, 99, 138, 35, 97, 176, 17, 67, 96, 32, 138, 96, 32, 176, 17, 35,
    66, 35, 45, 176, 18, 44, 75, 84, 88, 177, 4, 100, 68, 89, 36, 176, 13, 101, 35, 120, 45, 176,
    19, 44, 75, 81, 88, 75, 83, 88, 177, 4, 100, 68, 89, 27, 33, 89, 36, 176, 19, 101, 35, 120, 45,
    176, 20, 44, 177, 0, 18, 67, 85, 88, 177, 18, 18, 67, 176, 1, 97, 66, 176, 17, 43, 89, 176, 0,
    67, 176, 2, 37, 66, 177, 15, 2, 37, 66, 177, 16, 2, 37, 66, 176, 1, 22, 35, 32, 176, 3, 37, 80,
    88, 177, 1, 0, 67, 96, 176, 4, 37, 66, 138, 138, 32, 138, 35, 97, 176, 16, 42, 33, 35, 176, 1,
    97, 32, 138, 35, 97, 176, 16, 42, 33, 27, 177, 1, 0, 67, 96, 176, 2, 37, 66, 176, 2, 37, 97,
    176, 16, 42, 33, 89, 176, 15, 67, 71, 176, 16, 67, 71, 96, 176, 2, 98, 32, 176, 0, 80, 88, 176,
    64, 96, 89, 102, 176, 1, 99, 32, 176, 14, 67, 99, 184, 4, 0, 98, 32, 176, 0, 80, 88, 176, 64,
    96, 89, 102, 176, 1, 99, 96, 177, 0, 0, 19, 35, 68, 176, 1, 67, 176, 0, 62, 178, 1, 1, 1, 67,
    96, 66, 45, 176, 21, 44, 0, 177, 0, 2, 69, 84, 88, 176, 18, 35, 66, 32, 69, 176, 14, 35, 66,
    176, 13, 35, 176, 7, 96, 66, 32, 176, 20, 35, 66, 32, 96, 176, 1, 97, 183, 24, 24, 1, 0, 17, 0,
    19, 0, 66, 66, 66, 138, 96, 32, 176, 20, 67, 96, 176, 20, 35, 66, 177, 20, 8, 43, 176, 139, 43,
    27, 34, 89, 45, 176, 22, 44, 177, 0, 21, 43, 45, 176, 23, 44, 177, 1, 21, 43, 45, 176, 24, 44,
    177, 2, 21, 43, 45, 176, 25, 44, 177, 3, 21, 43, 45, 176, 26, 44, 177, 4, 21, 43, 45, 176, 27,
    44, 177, 5, 21, 43, 45, 176, 28, 44, 177, 6, 21, 43, 45, 176, 29, 44, 177, 7, 21, 43, 45, 176,
    30, 44, 177, 8, 21, 43, 45, 176, 31, 44, 177, 9, 21, 43, 45, 176, 43, 44, 35, 32, 176, 16, 98,
    102, 176, 1, 99, 176, 6, 96, 75, 84, 88, 35, 32, 46, 176, 1, 93, 27, 33, 33, 89, 45, 176, 44,
    44, 35, 32, 176, 16, 98, 102, 176, 1, 99, 176, 22, 96, 75, 84, 88, 35, 32, 46, 176, 1, 113, 27,
    33, 33, 89, 45, 176, 45, 44, 35, 32, 176, 16, 98, 102, 176, 1, 99, 176, 38, 96, 75, 84, 88, 35,
    32, 46, 176, 1, 114, 27, 33, 33, 89, 45, 176, 32, 44, 0, 176, 15, 43, 177, 0, 2, 69, 84, 88,
    176, 18, 35, 66, 32, 69, 176, 14, 35, 66, 176, 13, 35, 176, 7, 96, 66, 32, 96, 176, 1, 97, 181,
    24, 24, 1, 0, 17, 0, 66, 66, 138, 96, 177, 20, 8, 43, 176, 139, 43, 27, 34, 89, 45, 176, 33,
    44, 177, 0, 32, 43, 45, 176, 34, 44, 177, 1, 32, 43, 45, 176, 35, 44, 177, 2, 32, 43, 45, 176,
    36, 44, 177, 3, 32, 43, 45, 176, 37, 44, 177, 4, 32, 43, 45, 176, 38, 44, 177, 5, 32, 43, 45,
    176, 39, 44, 177, 6, 32, 43, 45, 176, 40, 44, 177, 7, 32, 43, 45, 176, 41, 44, 177, 8, 32, 43,
    45, 176, 42, 44, 177, 9, 32, 43, 45, 176, 46, 44, 32, 60, 176, 1, 96, 45, 176, 47, 44, 32, 96,
    176, 24, 96, 32, 67, 35, 176, 1, 96, 67, 176, 2, 37, 97, 176, 1, 96, 176, 46, 42, 33, 45, 176,
    48, 44, 176, 47, 43, 176, 47, 42, 45, 176, 49, 44, 32, 32, 71, 32, 32, 176, 14, 67, 99, 184, 4,
    0, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1, 99, 96, 35, 97, 56, 35, 32, 138, 85,
    88, 32, 71, 32, 32, 176, 14, 67, 99, 184, 4, 0, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102,
    176, 1, 99, 96, 35, 97, 56, 27, 33, 89, 45, 176, 50, 44, 0, 177, 0, 2, 69, 84, 88, 177, 14, 6,
    69, 66, 176, 1, 22, 176, 49, 42, 177, 5, 1, 21, 69, 88, 48, 89, 27, 34, 89, 45, 176, 51, 44, 0,
    176, 15, 43, 177, 0, 2, 69, 84, 88, 177, 14, 6, 69, 66, 176, 1, 22, 176, 49, 42, 177, 5, 1, 21,
    69, 88, 48, 89, 27, 34, 89, 45, 176, 52, 44, 32, 53, 176, 1, 96, 45, 176, 53, 44, 0, 177, 14,
    6, 69, 66, 176, 1, 69, 99, 184, 4, 0, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1, 99,
    176, 1, 43, 176, 14, 67, 99, 184, 4, 0, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1,
    99, 176, 1, 43, 176, 0, 22, 180, 0, 0, 0, 0, 0, 68, 62, 35, 56, 177, 52, 1, 21, 42, 33, 45,
    176, 54, 44, 32, 60, 32, 71, 32, 176, 14, 67, 99, 184, 4, 0, 98, 32, 176, 0, 80, 88, 176, 64,
    96, 89, 102, 176, 1, 99, 96, 176, 0, 67, 97, 56, 45, 176, 55, 44, 46, 23, 60, 45, 176, 56, 44,
    32, 60, 32, 71, 32, 176, 14, 67, 99, 184, 4, 0, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102,
    176, 1, 99, 96, 176, 0, 67, 97, 176, 1, 67, 99, 56, 45, 176, 57, 44, 177, 2, 0, 22, 37, 32, 46,
    32, 71, 176, 0, 35, 66, 176, 2, 37, 73, 138, 138, 71, 35, 71, 35, 97, 32, 88, 98, 27, 33, 89,
    176, 1, 35, 66, 178, 56, 1, 1, 21, 20, 42, 45, 176, 58, 44, 176, 0, 22, 176, 23, 35, 66, 176,
    4, 37, 176, 4, 37, 71, 35, 71, 35, 97, 177, 12, 0, 66, 176, 11, 67, 43, 101, 138, 46, 35, 32,
    32, 60, 138, 56, 45, 176, 59, 44, 176, 0, 22, 176, 23, 35, 66, 176, 4, 37, 176, 4, 37, 32, 46,
    71, 35, 71, 35, 97, 32, 176, 6, 35, 66, 177, 12, 0, 66, 176, 11, 67, 43, 32, 176, 96, 80, 88,
    32, 176, 64, 81, 88, 179, 4, 32, 5, 32, 27, 179, 4, 38, 5, 26, 89, 66, 66, 35, 32, 176, 10, 67,
    32, 138, 35, 71, 35, 71, 35, 97, 35, 70, 96, 176, 6, 67, 176, 2, 98, 32, 176, 0, 80, 88, 176,
    64, 96, 89, 102, 176, 1, 99, 96, 32, 176, 1, 43, 32, 138, 138, 97, 32, 176, 4, 67, 96, 100, 35,
    176, 5, 67, 97, 100, 80, 88, 176, 4, 67, 97, 27, 176, 5, 67, 96, 89, 176, 3, 37, 176, 2, 98,
    32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1, 99, 97, 35, 32, 32, 176, 4, 38, 35, 70, 97,
    56, 27, 35, 176, 10, 67, 70, 176, 2, 37, 176, 10, 67, 71, 35, 71, 35, 97, 96, 32, 176, 6, 67,
    176, 2, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1, 99, 96, 35, 32, 176, 1, 43, 35,
    176, 6, 67, 96, 176, 1, 43, 176, 5, 37, 97, 176, 5, 37, 176, 2, 98, 32, 176, 0, 80, 88, 176,
    64, 96, 89, 102, 176, 1, 99, 176, 4, 38, 97, 32, 176, 4, 37, 96, 100, 35, 176, 3, 37, 96, 100,
    80, 88, 33, 27, 35, 33, 89, 35, 32, 32, 176, 4, 38, 35, 70, 97, 56, 89, 45, 176, 60, 44, 176,
    0, 22, 176, 23, 35, 66, 32, 32, 32, 176, 5, 38, 32, 46, 71, 35, 71, 35, 97, 35, 60, 56, 45,
    176, 61, 44, 176, 0, 22, 176, 23, 35, 66, 32, 176, 10, 35, 66, 32, 32, 32, 70, 35, 71, 176, 1,
    43, 35, 97, 56, 45, 176, 62, 44, 176, 0, 22, 176, 23, 35, 66, 176, 3, 37, 176, 2, 37, 71, 35,
    71, 35, 97, 176, 0, 84, 88, 46, 32, 60, 35, 33, 27, 176, 2, 37, 176, 2, 37, 71, 35, 71, 35, 97,
    32, 176, 5, 37, 176, 4, 37, 71, 35, 71, 35, 97, 176, 6, 37, 176, 5, 37, 73, 176, 2, 37, 97,
    185, 8, 0, 8, 0, 99, 99, 35, 32, 88, 98, 27, 33, 89, 99, 184, 4, 0, 98, 32, 176, 0, 80, 88,
    176, 64, 96, 89, 102, 176, 1, 99, 96, 35, 46, 35, 32, 32, 60, 138, 56, 35, 33, 89, 45, 176, 63,
    44, 176, 0, 22, 176, 23, 35, 66, 32, 176, 10, 67, 32, 46, 71, 35, 71, 35, 97, 32, 96, 176, 32,
    96, 102, 176, 2, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1, 99, 35, 32, 32, 60, 138,
    56, 45, 176, 64, 44, 35, 32, 46, 70, 176, 2, 37, 70, 176, 23, 67, 88, 80, 27, 82, 89, 88, 32,
    60, 89, 46, 177, 48, 1, 20, 43, 45, 176, 65, 44, 35, 32, 46, 70, 176, 2, 37, 70, 176, 23, 67,
    88, 82, 27, 80, 89, 88, 32, 60, 89, 46, 177, 48, 1, 20, 43, 45, 176, 66, 44, 35, 32, 46, 70,
    176, 2, 37, 70, 176, 23, 67, 88, 80, 27, 82, 89, 88, 32, 60, 89, 35, 32, 46, 70, 176, 2, 37,
    70, 176, 23, 67, 88, 82, 27, 80, 89, 88, 32, 60, 89, 46, 177, 48, 1, 20, 43, 45, 176, 67, 44,
    176, 58, 43, 35, 32, 46, 70, 176, 2, 37, 70, 176, 23, 67, 88, 80, 27, 82, 89, 88, 32, 60, 89,
    46, 177, 48, 1, 20, 43, 45, 176, 68, 44, 176, 59, 43, 138, 32, 32, 60, 176, 6, 35, 66, 138, 56,
    35, 32, 46, 70, 176, 2, 37, 70, 176, 23, 67, 88, 80, 27, 82, 89, 88, 32, 60, 89, 46, 177, 48,
    1, 20, 43, 176, 6, 67, 46, 176, 48, 43, 45, 176, 69, 44, 176, 0, 22, 176, 4, 37, 176, 4, 38,
    32, 32, 32, 70, 35, 71, 97, 176, 12, 35, 66, 46, 71, 35, 71, 35, 97, 176, 11, 67, 43, 35, 32,
    60, 32, 46, 35, 56, 177, 48, 1, 20, 43, 45, 176, 70, 44, 177, 10, 4, 37, 66, 176, 0, 22, 176,
    4, 37, 176, 4, 37, 32, 46, 71, 35, 71, 35, 97, 32, 176, 6, 35, 66, 177, 12, 0, 66, 176, 11, 67,
    43, 32, 176, 96, 80, 88, 32, 176, 64, 81, 88, 179, 4, 32, 5, 32, 27, 179, 4, 38, 5, 26, 89, 66,
    66, 35, 32, 71, 176, 6, 67, 176, 2, 98, 32, 176, 0, 80, 88, 176, 64, 96, 89, 102, 176, 1, 99,
    96, 32, 176, 1, 43, 32, 138, 138, 97, 32, 176, 4, 67, 96, 100, 35, 176, 5, 67, 97, 100, 80, 88,
    176, 4, 67, 97, 27, 176, 5, 67, 96, 89, 176, 3, 37, 176, 2, 98, 32, 176, 0, 80, 88, 176, 64,
    96, 89, 102, 176, 1, 99, 97, 176, 2, 37, 70, 97, 56, 35, 32, 60, 35, 56, 27, 33, 32, 32, 70,
    35, 71, 176, 1, 43, 35, 97, 56, 33, 89, 177, 48, 1, 20, 43, 45, 176, 71, 44, 177, 0, 58, 43,
    46, 177, 48, 1, 20, 43, 45, 176, 72, 44, 177, 0, 59, 43, 33, 35, 32, 32, 60, 176, 6, 35, 66,
    35, 56, 177, 48, 1, 20, 43, 176, 6, 67, 46, 176, 48, 43, 45, 176, 73, 44, 176, 0, 21, 32, 71,
    176, 0, 35, 66, 178, 0, 1, 1, 21, 20, 19, 46, 176, 54, 42, 45, 176, 74, 44, 176, 0, 21, 32, 71,
    176, 0, 35, 66, 178, 0, 1, 1, 21, 20, 19, 46, 176, 54, 42, 45, 176, 75, 44, 177, 0, 1, 20, 19,
    176, 55, 42, 45, 176, 76, 44, 176, 57, 42, 45, 176, 77, 44, 176, 0, 22, 69, 35, 32, 46, 32, 70,
    138, 35, 97, 56, 177, 48, 1, 20, 43, 45, 176, 78, 44, 176, 10, 35, 66, 176, 77, 43, 45, 176,
    79, 44, 178, 0, 0, 70, 43, 45, 176, 80, 44, 178, 0, 1, 70, 43, 45, 176, 81, 44, 178, 1, 0, 70,
    43, 45, 176, 82, 44, 178, 1, 1, 70, 43, 45, 176, 83, 44, 178, 0, 0, 71, 43, 45, 176, 84, 44,
    178, 0, 1, 71, 43, 45, 176, 85, 44, 178, 1, 0, 71, 43, 45, 176, 86, 44, 178, 1, 1, 71, 43, 45,
    176, 87, 44, 179, 0, 0, 0, 67, 43, 45, 176, 88, 44, 179, 0, 1, 0, 67, 43, 45, 176, 89, 44, 179,
    1, 0, 0, 67, 43, 45, 176, 90, 44, 179, 1, 1, 0, 67, 43, 45, 176, 91, 44, 179, 0, 0, 1, 67, 43,
    45, 176, 92, 44, 179, 0, 1, 1, 67, 43, 45, 176, 93, 44, 179, 1, 0, 1, 67, 43, 45, 176, 94, 44,
    179, 1, 1, 1, 67, 43, 45, 176, 95, 44, 178, 0, 0, 69, 43, 45, 176, 96, 44, 178, 0, 1, 69, 43,
    45, 176, 97, 44, 178, 1, 0, 69, 43, 45, 176, 98, 44, 178, 1, 1, 69, 43, 45, 176, 99, 44, 178,
    0, 0, 72, 43, 45, 176, 100, 44, 178, 0, 1, 72, 43, 45, 176, 101, 44, 178, 1, 0, 72, 43, 45,
    176, 102, 44, 178, 1, 1, 72, 43, 45, 176, 103, 44, 179, 0, 0, 0, 68, 43, 45, 176, 104, 44, 179,
    0, 1, 0, 68, 43, 45, 176, 105, 44, 179, 1, 0, 0, 68, 43, 45, 176, 106, 44, 179, 1, 1, 0, 68,
    43, 45, 176, 107, 44, 179, 0, 0, 1, 68, 43, 45, 176, 108, 44, 179, 0, 1, 1, 68, 43, 45, 176,
    109, 44, 179, 1, 0, 1, 68, 43, 45, 176, 110, 44, 179, 1, 1, 1, 68, 43, 45, 176, 111, 44, 177,
    0, 60, 43, 46, 177, 48, 1, 20, 43, 45, 176, 112, 44, 177, 0, 60, 43, 176, 64, 43, 45, 176, 113,
    44, 177, 0, 60, 43, 176, 65, 43, 45, 176, 114, 44, 176, 0, 22, 177, 0, 60, 43, 176, 66, 43, 45,
    176, 115, 44, 177, 1, 60, 43, 176, 64, 43, 45, 176, 116, 44, 177, 1, 60, 43, 176, 65, 43, 45,
    176, 117, 44, 176, 0, 22, 177, 1, 60, 43, 176, 66, 43, 45, 176, 118, 44, 177, 0, 61, 43, 46,
    177, 48, 1, 20, 43, 45, 176, 119, 44, 177, 0, 61, 43, 176, 64, 43, 45, 176, 120, 44, 177, 0,
    61, 43, 176, 65, 43, 45, 176, 121, 44, 177, 0, 61, 43, 176, 66, 43, 45, 176, 122, 44, 177, 1,
    61, 43, 176, 64, 43, 45, 176, 123, 44, 177, 1, 61, 43, 176, 65, 43, 45, 176, 124, 44, 177, 1,
    61, 43, 176, 66, 43, 45, 176, 125, 44, 177, 0, 62, 43, 46, 177, 48, 1, 20, 43, 45, 176, 126,
    44, 177, 0, 62, 43, 176, 64, 43, 45, 176, 127, 44, 177, 0, 62, 43, 176, 65, 43, 45, 176, 128,
    44, 177, 0, 62, 43, 176, 66, 43, 45, 176, 129, 44, 177, 1, 62, 43, 176, 64, 43, 45, 176, 130,
    44, 177, 1, 62, 43, 176, 65, 43, 45, 176, 131, 44, 177, 1, 62, 43, 176, 66, 43, 45, 176, 132,
    44, 177, 0, 63, 43, 46, 177, 48, 1, 20, 43, 45, 176, 133, 44, 177, 0, 63, 43, 176, 64, 43, 45,
    176, 134, 44, 177, 0, 63, 43, 176, 65, 43, 45, 176, 135, 44, 177, 0, 63, 43, 176, 66, 43, 45,
    176, 136, 44, 177, 1, 63, 43, 176, 64, 43, 45, 176, 137, 44, 177, 1, 63, 43, 176, 65, 43, 45,
    176, 138, 44, 177, 1, 63, 43, 176, 66, 43, 45, 176, 139, 44, 178, 11, 0, 3, 69, 80, 88, 176, 6,
    27, 178, 4, 2, 3, 69, 88, 35, 33, 27, 33, 89, 89, 66, 43, 176, 8, 101, 176, 3, 36, 80, 120,
    177, 5, 1, 21, 69, 88, 48, 89, 45, 0, 0, 0, 0, 75, 184, 0, 200, 82, 88, 177, 1, 1, 142, 89,
    176, 1, 185, 8, 0, 8, 0, 99, 112, 177, 0, 7, 66, 64, 9, 113, 0, 89, 73, 57, 43, 0, 7, 0, 42,
    177, 0, 7, 66, 64, 16, 102, 8, 94, 4, 78, 8, 62, 8, 48, 7, 38, 5, 30, 4, 7, 10, 42, 177, 0, 7,
    66, 64, 16, 110, 6, 98, 2, 86, 6, 70, 6, 55, 5, 43, 3, 34, 2, 7, 10, 42, 177, 0, 14, 66, 65, 9,
    25, 192, 23, 192, 19, 192, 15, 192, 12, 64, 9, 192, 7, 192, 0, 7, 0, 11, 42, 177, 0, 21, 66,
    65, 9, 0, 64, 0, 64, 0, 64, 0, 64, 0, 64, 0, 64, 0, 64, 0, 7, 0, 11, 42, 185, 0, 3, 0, 0, 68,
    177, 36, 1, 136, 81, 88, 176, 64, 136, 88, 185, 0, 3, 0, 100, 68, 177, 40, 1, 136, 81, 88, 184,
    8, 0, 136, 88, 185, 0, 3, 0, 0, 68, 89, 27, 177, 39, 1, 136, 81, 88, 186, 8, 128, 0, 1, 4, 64,
    136, 99, 84, 88, 185, 0, 3, 0, 0, 68, 89, 89, 89, 89, 89, 64, 16, 104, 6, 96, 2, 80, 6, 64, 6,
    50, 5, 40, 3, 32, 2, 7, 14, 42, 184, 1, 255, 133, 176, 4, 141, 177, 2, 0, 68, 179, 5, 100, 6,
    0, 68, 68, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 97,
    0, 97, 0, 73, 0, 73, 2, 52, 0, 0, 2, 62, 255, 245, 0, 97, 0, 97, 0, 73, 0, 73, 2, 52, 255, 245,
    255, 245, 2, 62, 255, 245, 255, 245, 0, 99, 0, 99, 0, 74, 0, 74, 2, 177, 0, 0, 2, 15, 0, 0,
    255, 43, 2, 189, 255, 244, 2, 27, 255, 244, 255, 43, 0, 99, 0, 99, 0, 74, 0, 74, 2, 177, 255,
    244, 2, 239, 2, 15, 255, 244, 255, 43, 2, 189, 255, 244, 2, 239, 2, 27, 255, 244, 255, 43, 0,
    99, 0, 99, 0, 74, 0, 74, 2, 177, 0, 0, 2, 238, 2, 15, 0, 0, 255, 43, 2, 189, 255, 244, 3, 12,
    2, 27, 255, 244, 255, 43, 0, 80, 0, 80, 0, 59, 0, 59, 0, 215, 255, 54, 0, 222, 255, 45, 0, 80,
    0, 80, 0, 59, 0, 59, 2, 227, 1, 66, 3, 13, 2, 153, 1, 144, 1, 33, 2, 234, 1, 57, 3, 36, 2, 161,
    1, 135, 1, 33, 0, 0, 0, 0, 0, 0, 0, 47, 0, 59, 0, 71, 0, 83, 0, 95, 0, 107, 0, 119, 0, 131, 0,
    203, 1, 26, 1, 95, 1, 194, 1, 249, 2, 64, 2, 108, 2, 120, 2, 132, 2, 144, 2, 156, 2, 168, 2,
    206, 3, 29, 3, 70, 3, 91, 3, 103, 3, 115, 3, 127, 3, 139, 3, 151, 3, 182, 3, 221, 3, 249, 4,
    11, 4, 64, 4, 109, 4, 121, 4, 185, 4, 197, 4, 209, 4, 221, 4, 233, 4, 245, 5, 1, 5, 102, 5,
    114, 5, 172, 5, 234, 6, 55, 6, 118, 6, 204, 6, 236, 7, 25, 7, 37, 7, 49, 7, 61, 7, 73, 7, 85,
    7, 116, 7, 160, 7, 203, 7, 239, 7, 251, 8, 40, 8, 131, 8, 143, 8, 155, 8, 167, 8, 179, 8, 191,
    8, 203, 8, 215, 9, 136, 9, 247, 10, 59, 10, 157, 10, 254, 11, 96, 11, 168, 11, 180, 11, 192,
    11, 204, 11, 216, 11, 228, 12, 56, 12, 118, 13, 33, 13, 89, 13, 153, 13, 174, 13, 186, 13, 198,
    13, 210, 13, 222, 13, 234, 13, 246, 14, 2, 14, 34, 14, 73, 14, 117, 14, 135, 14, 229, 15, 46,
    15, 58, 15, 115, 15, 127, 15, 139, 15, 151, 15, 163, 15, 175, 15, 187, 16, 30, 16, 42, 16, 138,
    16, 216, 17, 74, 17, 154, 17, 238, 18, 130, 18, 187, 18, 253, 19, 9, 19, 21, 19, 33, 19, 45,
    19, 57, 19, 88, 19, 132, 19, 172, 19, 217, 19, 229, 19, 241, 20, 29, 20, 162, 21, 67, 21, 238,
    22, 173, 23, 50, 23, 126, 23, 215, 24, 92, 24, 251, 25, 104, 25, 171, 25, 247, 26, 32, 26, 115,
    26, 229, 27, 22, 27, 124, 27, 235, 28, 27, 28, 151, 28, 251, 29, 54, 29, 84, 29, 146, 29, 235,
    30, 27, 30, 97, 30, 181, 30, 217, 31, 54, 31, 135, 31, 150, 31, 165, 31, 180, 31, 195, 31, 210,
    31, 225, 31, 240, 31, 255, 32, 14, 32, 29, 32, 44, 32, 59, 32, 74, 32, 93, 32, 109, 32, 125,
    32, 141, 32, 175, 32, 219, 32, 237, 32, 255, 33, 15, 33, 62, 33, 128, 33, 220, 34, 55, 34, 69,
    34, 120, 34, 253, 35, 15, 35, 32, 35, 67, 35, 102, 35, 172, 35, 244, 36, 23, 36, 57, 36, 82,
    36, 90, 36, 119, 36, 131, 36, 143, 36, 164, 36, 185, 36, 197, 36, 220, 36, 253, 37, 12, 37, 45,
    37, 60, 37, 60, 37, 129, 37, 244, 38, 81, 38, 179, 39, 8, 39, 45, 39, 70, 39, 99, 39, 125, 39,
    146, 39, 169, 39, 192, 39, 214, 40, 27, 40, 57, 40, 91, 40, 99, 40, 248, 41, 127, 41, 244, 42,
    80, 42, 126, 43, 8, 43, 140, 44, 11, 44, 83, 44, 104, 44, 140, 44, 179, 44, 194, 44, 226, 44,
    241, 45, 49, 45, 62, 45, 104, 45, 121, 45, 138, 45, 155, 45, 172, 45, 189, 45, 206, 45, 223,
    45, 240, 46, 15, 46, 42, 46, 107, 46, 120, 46, 192, 46, 205, 46, 237, 47, 43, 47, 52, 47, 61,
    47, 70, 47, 79, 47, 88, 47, 97, 47, 106, 47, 115, 47, 129, 47, 138, 47, 147, 47, 156, 47, 170,
    0, 0, 0, 2, 0, 6, 0, 0, 2, 55, 2, 177, 0, 7, 0, 10, 0, 43, 64, 40, 9, 1, 4, 2, 1, 76, 5, 1, 4,
    0, 0, 1, 4, 0, 104, 0, 2, 2, 80, 77, 3, 1, 1, 1, 81, 1, 78, 8, 8, 8, 10, 8, 10, 17, 17, 17, 16,
    6, 11, 26, 43, 37, 33, 7, 35, 19, 51, 19, 35, 39, 3, 3, 1, 159, 254, 251, 52, 96, 221, 120,
    220, 100, 75, 107, 108, 173, 173, 2, 177, 253, 79, 250, 1, 104, 254, 152, 255, 255, 0, 6, 0, 0,
    2, 55, 3, 143, 0, 34, 0, 2, 0, 0, 0, 3, 0, 254, 1, 181, 0, 0, 255, 255, 0, 6, 0, 0, 2, 55, 3,
    158, 0, 34, 0, 2, 0, 0, 0, 3, 0, 255, 1, 185, 0, 0, 255, 255, 0, 6, 0, 0, 2, 55, 3, 146, 0, 34,
    0, 2, 0, 0, 0, 3, 1, 4, 1, 226, 0, 0, 255, 255, 0, 6, 0, 0, 2, 55, 3, 126, 0, 34, 0, 2, 0, 0,
    0, 3, 0, 249, 1, 223, 0, 0, 255, 255, 0, 6, 0, 0, 2, 55, 3, 143, 0, 34, 0, 2, 0, 0, 0, 3, 0,
    252, 1, 171, 0, 0, 255, 255, 0, 6, 0, 0, 2, 55, 3, 194, 0, 34, 0, 2, 0, 0, 0, 3, 1, 6, 1, 175,
    0, 0, 255, 255, 0, 6, 0, 0, 2, 55, 3, 132, 0, 34, 0, 2, 0, 0, 0, 3, 1, 8, 1, 228, 0, 0, 0, 2,
    255, 244, 0, 0, 2, 250, 2, 177, 0, 15, 0, 18, 0, 70, 64, 67, 17, 1, 4, 1, 75, 0, 5, 0, 6, 8, 5,
    6, 103, 10, 1, 8, 0, 1, 7, 8, 1, 103, 0, 4, 4, 3, 95, 0, 3, 3, 80, 77, 9, 1, 7, 7, 0, 95, 2, 1,
    0, 0, 81, 0, 78, 16, 16, 0, 0, 16, 18, 16, 18, 0, 15, 0, 15, 17, 17, 17, 17, 17, 17, 17, 11,
    11, 29, 43, 37, 21, 33, 39, 33, 7, 35, 1, 33, 7, 33, 23, 51, 21, 35, 23, 39, 3, 3, 2, 250, 254,
    208, 40, 254, 244, 65, 97, 1, 18, 1, 203, 11, 254, 203, 56, 255, 236, 59, 135, 84, 137, 76, 76,
    173, 173, 2, 177, 76, 226, 76, 235, 174, 1, 107, 254, 149, 0, 0, 3, 0, 100, 0, 0, 2, 51, 2,
    177, 0, 13, 0, 22, 0, 31, 0, 60, 64, 57, 13, 1, 4, 2, 1, 76, 0, 2, 0, 4, 5, 2, 4, 103, 6, 1, 3,
    3, 1, 95, 0, 1, 1, 80, 77, 7, 1, 5, 5, 0, 95, 0, 0, 0, 81, 0, 78, 23, 23, 14, 14, 23, 31, 23,
    30, 29, 27, 14, 22, 14, 21, 39, 33, 35, 8, 11, 25, 43, 0, 22, 21, 20, 33, 35, 17, 51, 50, 22,
    21, 20, 6, 7, 39, 21, 51, 50, 54, 53, 52, 38, 35, 18, 54, 53, 52, 38, 35, 35, 21, 51, 1, 219,
    88, 254, 239, 190, 163, 131, 139, 75, 54, 209, 104, 60, 77, 81, 82, 101, 89, 86, 69, 113, 95,
    1, 96, 76, 80, 196, 2, 177, 86, 88, 60, 80, 11, 250, 217, 58, 53, 60, 46, 253, 230, 50, 70, 68,
    60, 248, 0, 1, 0, 55, 255, 244, 2, 28, 2, 189, 0, 26, 0, 52, 64, 49, 2, 1, 0, 3, 14, 3, 2, 1,
    0, 15, 1, 2, 1, 3, 76, 0, 0, 0, 3, 97, 4, 1, 3, 3, 86, 77, 0, 1, 1, 2, 97, 0, 2, 2, 87, 2, 78,
    0, 0, 0, 26, 0, 25, 37, 36, 36, 5, 11, 25, 43, 0, 22, 23, 7, 38, 35, 34, 6, 21, 20, 22, 51, 50,
    54, 55, 23, 6, 6, 35, 34, 38, 38, 53, 52, 54, 54, 51, 1, 147, 85, 44, 52, 63, 70, 86, 105, 104,
    86, 44, 66, 37, 47, 32, 100, 65, 84, 131, 73, 76, 130, 80, 2, 189, 32, 36, 61, 51, 132, 146,
    142, 135, 30, 27, 60, 33, 44, 83, 161, 113, 113, 161, 82, 0, 1, 0, 55, 255, 15, 2, 28, 2, 189,
    0, 46, 0, 63, 64, 60, 33, 1, 4, 3, 45, 34, 2, 5, 4, 46, 3, 2, 3, 2, 5, 13, 1, 1, 2, 12, 1, 0,
    1, 5, 76, 0, 5, 0, 2, 1, 5, 2, 105, 0, 1, 0, 0, 1, 0, 101, 0, 4, 4, 3, 97, 0, 3, 3, 86, 4, 78,
    36, 36, 40, 20, 36, 40, 6, 11, 28, 43, 36, 6, 7, 21, 22, 22, 21, 20, 6, 35, 34, 38, 39, 55, 22,
    51, 50, 54, 53, 52, 38, 35, 55, 46, 2, 53, 52, 54, 54, 51, 50, 22, 23, 7, 38, 35, 34, 6, 21,
    20, 22, 51, 50, 54, 55, 23, 2, 0, 83, 53, 48, 45, 70, 54, 28, 48, 15, 25, 30, 33, 23, 27, 42,
    47, 11, 77, 117, 65, 76, 130, 80, 62, 85, 44, 52, 63, 70, 86, 105, 104, 86, 44, 66, 37, 47, 36,
    41, 5, 46, 4, 47, 34, 48, 52, 13, 11, 52, 16, 19, 21, 21, 21, 88, 7, 87, 155, 107, 113, 161,
    82, 32, 36, 61, 51, 132, 146, 142, 135, 30, 27, 60, 0, 2, 0, 100, 0, 0, 2, 77, 2, 177, 0, 8, 0,
    18, 0, 44, 64, 41, 5, 1, 3, 3, 1, 95, 4, 1, 1, 1, 80, 77, 0, 2, 2, 0, 95, 0, 0, 0, 81, 0, 78,
    9, 9, 0, 0, 9, 18, 9, 17, 12, 10, 0, 8, 0, 7, 36, 6, 11, 23, 43, 0, 22, 21, 20, 6, 35, 35, 17,
    51, 7, 17, 51, 50, 54, 53, 52, 38, 38, 35, 1, 144, 189, 189, 135, 165, 144, 49, 77, 96, 120,
    62, 96, 65, 2, 177, 145, 196, 191, 157, 2, 177, 76, 253, 230, 118, 155, 109, 117, 39, 0, 0, 2,
    0, 20, 0, 0, 2, 89, 2, 177, 0, 12, 0, 26, 0, 60, 64, 57, 5, 1, 2, 6, 1, 1, 7, 2, 1, 103, 0, 4,
    4, 3, 95, 8, 1, 3, 3, 80, 77, 9, 1, 7, 7, 0, 95, 0, 0, 0, 81, 0, 78, 13, 13, 0, 0, 13, 26, 13,
    25, 24, 23, 22, 21, 20, 18, 0, 12, 0, 11, 17, 17, 36, 10, 11, 25, 43, 0, 22, 21, 20, 6, 35, 35,
    17, 35, 53, 51, 17, 51, 18, 54, 53, 52, 38, 38, 35, 35, 21, 51, 21, 35, 21, 51, 1, 156, 189,
    189, 135, 165, 92, 92, 144, 124, 120, 62, 96, 65, 70, 157, 157, 77, 2, 177, 145, 196, 191, 157,
    1, 62, 70, 1, 45, 253, 154, 118, 155, 109, 117, 39, 225, 70, 243, 0, 1, 0, 100, 0, 0, 1, 225,
    2, 177, 0, 11, 0, 41, 64, 38, 0, 1, 0, 2, 3, 1, 2, 103, 0, 0, 0, 5, 95, 0, 5, 5, 80, 77, 0, 3,
    3, 4, 95, 0, 4, 4, 81, 4, 78, 17, 17, 17, 17, 17, 16, 6, 11, 28, 43, 1, 33, 21, 51, 21, 35, 21,
    33, 21, 33, 17, 33, 1, 206, 254, 245, 232, 232, 1, 30, 254, 131, 1, 117, 2, 101, 225, 76, 236,
    76, 2, 177, 0, 255, 255, 0, 100, 0, 0, 1, 225, 3, 143, 0, 34, 0, 16, 0, 0, 0, 3, 0, 254, 1,
    184, 0, 0, 255, 255, 0, 100, 0, 0, 1, 225, 3, 158, 0, 34, 0, 16, 0, 0, 0, 3, 0, 255, 1, 188, 0,
    0, 255, 255, 0, 100, 0, 0, 1, 225, 3, 146, 0, 34, 0, 16, 0, 0, 0, 3, 1, 4, 1, 229, 0, 0, 255,
    255, 0, 100, 0, 0, 1, 225, 3, 126, 0, 34, 0, 16, 0, 0, 0, 3, 0, 249, 1, 226, 0, 0, 255, 255, 0,
    100, 0, 0, 1, 225, 3, 143, 0, 34, 0, 16, 0, 0, 0, 3, 0, 252, 1, 174, 0, 0, 0, 1, 0, 100, 0, 0,
    1, 210, 2, 177, 0, 9, 0, 35, 64, 32, 0, 2, 0, 3, 4, 2, 3, 103, 0, 1, 1, 0, 95, 0, 0, 0, 80, 77,
    0, 4, 4, 81, 4, 78, 17, 17, 17, 17, 16, 5, 11, 27, 43, 19, 33, 7, 33, 21, 51, 21, 35, 17, 35,
    100, 1, 110, 11, 254, 252, 225, 225, 95, 2, 177, 76, 235, 75, 254, 209, 0, 0, 1, 0, 55, 255,
    244, 2, 57, 2, 189, 0, 29, 0, 65, 64, 62, 2, 1, 0, 5, 3, 1, 3, 0, 15, 1, 1, 2, 20, 1, 4, 1, 4,
    76, 0, 3, 0, 2, 1, 3, 2, 103, 0, 0, 0, 5, 97, 6, 1, 5, 5, 86, 77, 0, 1, 1, 4, 97, 0, 4, 4, 87,
    4, 78, 0, 0, 0, 29, 0, 28, 34, 17, 18, 37, 37, 7, 11, 27, 43, 0, 22, 23, 7, 38, 38, 35, 34, 6,
    6, 21, 20, 22, 51, 50, 55, 53, 35, 39, 51, 17, 6, 35, 34, 38, 53, 52, 54, 54, 51, 1, 163, 95,
    47, 56, 37, 68, 46, 53, 89, 56, 95, 93, 76, 55, 122, 11, 227, 107, 118, 136, 153, 81, 137, 81,
    2, 189, 37, 39, 58, 30, 26, 57, 125, 96, 145, 134, 31, 208, 77, 254, 179, 61, 182, 175, 112,
    161, 83, 0, 0, 1, 0, 100, 0, 0, 2, 68, 2, 177, 0, 11, 0, 33, 64, 30, 0, 3, 0, 0, 1, 3, 0, 103,
    4, 1, 2, 2, 80, 77, 5, 1, 1, 1, 81, 1, 78, 17, 17, 17, 17, 17, 16, 6, 11, 28, 43, 1, 33, 17,
    35, 17, 51, 17, 33, 17, 51, 17, 35, 1, 229, 254, 222, 95, 95, 1, 34, 95, 95, 1, 67, 254, 189,
    2, 177, 254, 224, 1, 32, 253, 79, 0, 0, 1, 0, 100, 0, 0, 0, 195, 2, 177, 0, 3, 0, 19, 64, 16,
    0, 1, 1, 80, 77, 0, 0, 0, 81, 0, 78, 17, 16, 2, 11, 24, 43, 51, 35, 17, 51, 195, 95, 95, 2,
    177, 255, 255, 0, 27, 0, 0, 1, 11, 3, 143, 0, 34, 0, 25, 0, 0, 0, 3, 0, 254, 1, 41, 0, 0, 255,
    255, 0, 94, 0, 0, 1, 15, 3, 158, 0, 34, 0, 25, 0, 0, 0, 3, 0, 255, 1, 45, 0, 0, 255, 255, 255,
    236, 0, 0, 1, 56, 3, 146, 0, 34, 0, 25, 0, 0, 0, 3, 1, 4, 1, 86, 0, 0, 255, 255, 255, 240, 0,
    0, 1, 53, 3, 126, 0, 34, 0, 25, 0, 0, 0, 3, 0, 249, 1, 83, 0, 0, 255, 255, 0, 17, 0, 0, 1, 1,
    3, 143, 0, 34, 0, 25, 0, 0, 0, 3, 0, 252, 1, 31, 0, 0, 0, 1, 0, 5, 255, 119, 0, 210, 2, 177, 0,
    10, 0, 18, 64, 15, 4, 3, 2, 0, 73, 0, 0, 0, 80, 0, 78, 25, 1, 11, 23, 43, 55, 20, 6, 7, 39, 62,
    2, 53, 17, 51, 210, 89, 91, 25, 46, 46, 18, 95, 96, 102, 102, 29, 69, 18, 42, 60, 48, 2, 77, 0,
    0, 2, 0, 100, 0, 0, 2, 77, 2, 177, 0, 3, 0, 9, 0, 29, 64, 26, 7, 1, 0, 1, 1, 76, 3, 1, 1, 1,
    80, 77, 2, 1, 0, 0, 81, 0, 78, 18, 18, 17, 16, 4, 11, 26, 43, 51, 35, 17, 51, 19, 1, 35, 1, 1,
    51, 195, 95, 95, 114, 1, 24, 117, 254, 240, 1, 6, 108, 2, 177, 254, 197, 254, 138, 1, 112, 1,
    65, 0, 0, 1, 0, 100, 0, 0, 1, 222, 2, 177, 0, 5, 0, 25, 64, 22, 0, 2, 2, 80, 77, 0, 0, 0, 1,
    96, 0, 1, 1, 81, 1, 78, 17, 17, 16, 3, 11, 25, 43, 55, 33, 7, 33, 17, 51, 195, 1, 27, 11, 254,
    145, 95, 83, 83, 2, 177, 255, 255, 0, 100, 0, 0, 1, 222, 2, 177, 0, 34, 0, 33, 0, 0, 1, 7, 0,
    250, 1, 229, 254, 182, 0, 9, 177, 1, 1, 184, 254, 182, 176, 53, 43, 0, 0, 1, 0, 62, 0, 0, 2,
    204, 2, 177, 0, 16, 0, 40, 64, 37, 14, 7, 4, 3, 1, 3, 1, 76, 0, 1, 3, 0, 3, 1, 0, 128, 4, 1, 3,
    3, 80, 77, 2, 1, 0, 0, 81, 0, 78, 18, 17, 20, 20, 16, 5, 11, 27, 43, 33, 35, 3, 38, 39, 3, 35,
    3, 20, 7, 3, 35, 19, 51, 19, 19, 51, 2, 204, 92, 24, 15, 2, 149, 89, 157, 13, 23, 90, 57, 128,
    145, 138, 129, 1, 55, 183, 98, 253, 254, 2, 3, 125, 164, 254, 208, 2, 177, 254, 11, 1, 245, 0,
    1, 0, 100, 0, 0, 2, 71, 2, 177, 0, 15, 0, 30, 64, 27, 10, 2, 2, 0, 2, 1, 76, 3, 1, 2, 2, 80,
    77, 1, 1, 0, 0, 81, 0, 78, 21, 17, 21, 16, 4, 11, 26, 43, 33, 35, 1, 22, 22, 21, 17, 35, 17,
    51, 1, 38, 38, 53, 17, 51, 2, 71, 127, 254, 232, 6, 7, 89, 124, 1, 27, 3, 10, 89, 2, 73, 69,
    117, 83, 254, 196, 2, 177, 253, 182, 26, 130, 54, 1, 120, 255, 255, 0, 100, 0, 0, 2, 71, 3,
    132, 0, 34, 0, 36, 0, 0, 0, 3, 1, 8, 2, 38, 0, 0, 0, 2, 0, 55, 255, 244, 2, 125, 2, 189, 0, 15,
    0, 25, 0, 44, 64, 41, 5, 1, 3, 3, 1, 97, 4, 1, 1, 1, 86, 77, 0, 2, 2, 0, 97, 0, 0, 0, 87, 0,
    78, 16, 16, 0, 0, 16, 25, 16, 24, 22, 20, 0, 15, 0, 14, 38, 6, 11, 23, 43, 0, 22, 22, 21, 20,
    6, 6, 35, 34, 38, 38, 53, 52, 54, 54, 51, 6, 6, 21, 20, 22, 51, 50, 17, 16, 35, 1, 177, 131,
    73, 73, 131, 87, 87, 131, 73, 73, 132, 86, 90, 100, 101, 89, 190, 190, 2, 189, 83, 160, 114,
    112, 160, 84, 82, 160, 113, 111, 162, 85, 78, 136, 144, 143, 134, 1, 22, 1, 23, 255, 255, 0,
    55, 255, 244, 2, 125, 3, 143, 0, 34, 0, 38, 0, 0, 0, 3, 0, 254, 1, 240, 0, 0, 255, 255, 0, 55,
    255, 244, 2, 125, 3, 158, 0, 34, 0, 38, 0, 0, 0, 3, 0, 255, 1, 244, 0, 0, 255, 255, 0, 55, 255,
    244, 2, 125, 3, 158, 0, 34, 0, 38, 0, 0, 0, 3, 1, 0, 1, 244, 0, 0, 255, 255, 0, 55, 255, 244,
    2, 125, 3, 146, 0, 34, 0, 38, 0, 0, 0, 3, 1, 4, 2, 29, 0, 0, 255, 255, 0, 55, 255, 244, 2, 125,
    3, 126, 0, 34, 0, 38, 0, 0, 0, 3, 0, 249, 2, 26, 0, 0, 255, 255, 0, 55, 255, 244, 2, 125, 3,
    143, 0, 34, 0, 38, 0, 0, 0, 3, 0, 252, 1, 230, 0, 0, 0, 3, 0, 55, 255, 129, 2, 125, 3, 51, 0,
    23, 0, 31, 0, 39, 0, 72, 64, 69, 23, 20, 2, 2, 1, 37, 36, 29, 28, 4, 3, 2, 11, 8, 2, 0, 3, 3,
    76, 22, 21, 2, 1, 74, 10, 9, 2, 0, 73, 4, 1, 2, 2, 1, 97, 0, 1, 1, 86, 77, 5, 1, 3, 3, 0, 97,
    0, 0, 0, 87, 0, 78, 32, 32, 24, 24, 32, 39, 32, 38, 24, 31, 24, 30, 42, 37, 6, 11, 24, 43, 0,
    22, 21, 20, 6, 6, 35, 34, 39, 7, 39, 55, 38, 38, 53, 52, 54, 54, 51, 50, 23, 55, 23, 7, 6, 6,
    21, 20, 23, 19, 38, 35, 18, 17, 52, 38, 39, 3, 22, 51, 2, 46, 79, 73, 131, 87, 36, 31, 35, 79,
    40, 71, 79, 73, 132, 86, 37, 29, 37, 79, 42, 230, 100, 82, 158, 27, 23, 190, 42, 42, 156, 25,
    25, 2, 116, 165, 119, 112, 160, 84, 7, 122, 21, 128, 40, 163, 118, 111, 162, 85, 7, 125, 21,
    131, 44, 136, 144, 185, 61, 2, 9, 5, 253, 211, 1, 22, 99, 122, 29, 253, 245, 5, 255, 255, 0,
    55, 255, 244, 2, 125, 3, 132, 0, 34, 0, 38, 0, 0, 0, 3, 1, 8, 2, 31, 0, 0, 0, 2, 0, 100, 0, 0,
    2, 37, 2, 177, 0, 10, 0, 19, 0, 48, 64, 45, 6, 1, 4, 0, 0, 1, 4, 0, 103, 0, 3, 3, 2, 95, 5, 1,
    2, 2, 80, 77, 0, 1, 1, 81, 1, 78, 11, 11, 0, 0, 11, 19, 11, 18, 17, 15, 0, 10, 0, 9, 17, 36, 7,
    11, 24, 43, 0, 22, 21, 20, 6, 35, 35, 21, 35, 17, 51, 18, 54, 53, 52, 38, 35, 35, 17, 51, 1,
    153, 140, 146, 121, 87, 95, 181, 80, 87, 87, 81, 85, 83, 2, 177, 107, 106, 113, 110, 253, 2,
    177, 254, 151, 64, 83, 74, 66, 254, 225, 0, 0, 2, 0, 100, 0, 0, 2, 37, 2, 177, 0, 12, 0, 21, 0,
    52, 64, 49, 6, 1, 3, 0, 4, 5, 3, 4, 103, 7, 1, 5, 0, 0, 1, 5, 0, 103, 0, 2, 2, 80, 77, 0, 1, 1,
    81, 1, 78, 13, 13, 0, 0, 13, 21, 13, 20, 19, 17, 0, 12, 0, 11, 17, 17, 36, 8, 11, 25, 43, 0,
    22, 21, 20, 6, 35, 35, 21, 35, 17, 51, 21, 51, 18, 54, 53, 52, 38, 35, 35, 17, 51, 1, 153, 140,
    146, 121, 87, 95, 95, 86, 81, 86, 87, 81, 85, 83, 2, 59, 108, 109, 116, 111, 127, 2, 177, 118,
    254, 143, 66, 85, 77, 67, 254, 217, 0, 0, 2, 0, 55, 255, 153, 2, 154, 2, 189, 0, 21, 0, 31, 0,
    53, 64, 50, 3, 2, 2, 0, 73, 5, 1, 2, 3, 0, 3, 2, 0, 128, 0, 4, 4, 1, 97, 0, 1, 1, 86, 77, 0, 3,
    3, 0, 97, 0, 0, 0, 87, 0, 78, 0, 0, 29, 27, 25, 23, 0, 21, 0, 21, 38, 37, 6, 11, 24, 43, 36,
    22, 23, 7, 38, 38, 35, 34, 38, 38, 53, 52, 54, 54, 51, 50, 22, 22, 21, 20, 6, 7, 36, 22, 51,
    50, 17, 16, 35, 34, 6, 21, 2, 22, 90, 42, 62, 60, 108, 92, 86, 130, 73, 73, 132, 86, 87, 131,
    73, 80, 78, 254, 189, 101, 89, 190, 190, 90, 100, 39, 33, 29, 80, 53, 40, 81, 159, 113, 111,
    162, 85, 83, 160, 114, 121, 143, 41, 161, 134, 1, 22, 1, 23, 136, 144, 0, 2, 0, 100, 0, 0, 2,
    68, 2, 177, 0, 13, 0, 22, 0, 50, 64, 47, 11, 1, 0, 4, 1, 76, 6, 1, 4, 0, 0, 1, 4, 0, 103, 0, 5,
    5, 2, 95, 0, 2, 2, 80, 77, 3, 1, 1, 1, 81, 1, 78, 15, 14, 21, 19, 14, 22, 15, 22, 22, 33, 17,
    16, 7, 11, 26, 43, 1, 35, 17, 35, 17, 51, 50, 22, 21, 20, 6, 7, 19, 35, 3, 50, 54, 53, 52, 38,
    35, 35, 21, 1, 46, 107, 95, 181, 129, 133, 74, 75, 186, 113, 176, 75, 76, 77, 85, 85, 1, 36,
    254, 220, 2, 177, 98, 97, 72, 90, 23, 254, 203, 1, 109, 61, 68, 64, 57, 250, 0, 1, 0, 25, 255,
    244, 1, 249, 2, 189, 0, 41, 0, 46, 64, 43, 24, 23, 3, 2, 4, 2, 0, 1, 76, 0, 0, 0, 3, 97, 4, 1,
    3, 3, 86, 77, 0, 2, 2, 1, 97, 0, 1, 1, 87, 1, 78, 0, 0, 0, 41, 0, 40, 36, 45, 37, 5, 11, 25,
    43, 0, 22, 23, 7, 38, 38, 35, 34, 6, 21, 20, 22, 22, 23, 30, 2, 21, 20, 6, 6, 35, 34, 39, 55,
    22, 22, 51, 50, 54, 53, 52, 38, 38, 39, 38, 38, 53, 52, 54, 54, 51, 1, 83, 98, 46, 52, 39, 75,
    43, 54, 70, 24, 65, 62, 65, 86, 53, 59, 111, 76, 143, 91, 52, 42, 86, 53, 64, 84, 26, 63, 60,
    106, 98, 55, 99, 63, 2, 189, 39, 41, 58, 31, 29, 50, 48, 30, 41, 34, 19, 20, 46, 81, 62, 60,
    92, 52, 89, 58, 34, 35, 63, 60, 34, 45, 36, 18, 32, 90, 77, 52, 82, 46, 0, 1, 0, 15, 0, 0, 1,
    251, 2, 177, 0, 7, 0, 27, 64, 24, 2, 1, 0, 0, 3, 95, 0, 3, 3, 80, 77, 0, 1, 1, 81, 1, 78, 17,
    17, 17, 16, 4, 11, 26, 43, 1, 35, 17, 35, 17, 35, 53, 33, 1, 241, 191, 95, 196, 1, 236, 2, 96,
    253, 160, 2, 96, 81, 0, 0, 1, 0, 90, 255, 244, 2, 60, 2, 177, 0, 18, 0, 27, 64, 24, 3, 1, 1, 1,
    80, 77, 0, 2, 2, 0, 97, 0, 0, 0, 87, 0, 78, 19, 35, 19, 35, 4, 11, 26, 43, 37, 20, 6, 6, 35,
    34, 38, 53, 17, 51, 17, 20, 22, 51, 50, 54, 53, 17, 51, 2, 60, 57, 109, 76, 115, 125, 95, 72,
    73, 74, 72, 96, 221, 69, 105, 59, 127, 106, 1, 212, 254, 51, 80, 80, 79, 81, 1, 205, 0, 255,
    255, 0, 90, 255, 244, 2, 60, 3, 143, 0, 34, 0, 53, 0, 0, 0, 3, 0, 254, 1, 225, 0, 0, 255, 255,
    0, 90, 255, 244, 2, 60, 3, 158, 0, 34, 0, 53, 0, 0, 0, 3, 0, 255, 1, 229, 0, 0, 255, 255, 0,
    90, 255, 244, 2, 60, 3, 146, 0, 34, 0, 53, 0, 0, 0, 3, 1, 4, 2, 14, 0, 0, 255, 255, 0, 90, 255,
    244, 2, 60, 3, 126, 0, 34, 0, 53, 0, 0, 0, 3, 0, 249, 2, 11, 0, 0, 255, 255, 0, 90, 255, 244,
    2, 60, 3, 143, 0, 34, 0, 53, 0, 0, 0, 3, 0, 252, 1, 215, 0, 0, 0, 1, 0, 6, 0, 0, 2, 38, 2, 177,
    0, 6, 0, 27, 64, 24, 4, 1, 0, 1, 1, 76, 2, 1, 1, 1, 80, 77, 0, 0, 0, 81, 0, 78, 18, 17, 16, 3,
    11, 25, 43, 33, 35, 3, 51, 19, 19, 51, 1, 74, 102, 222, 102, 173, 173, 96, 2, 177, 253, 182, 2,
    74, 0, 1, 0, 25, 0, 0, 3, 33, 2, 177, 0, 12, 0, 33, 64, 30, 10, 7, 2, 3, 0, 2, 1, 76, 4, 3, 2,
    2, 2, 80, 77, 1, 1, 0, 0, 81, 0, 78, 18, 18, 17, 18, 16, 5, 11, 27, 43, 33, 35, 3, 3, 35, 3,
    51, 19, 19, 51, 19, 19, 51, 2, 149, 122, 127, 128, 119, 140, 93, 111, 133, 101, 136, 115, 87,
    2, 65, 253, 191, 2, 177, 253, 162, 2, 94, 253, 162, 2, 94, 0, 1, 0, 5, 0, 0, 2, 23, 2, 177, 0,
    11, 0, 32, 64, 29, 11, 8, 5, 2, 4, 0, 2, 1, 76, 3, 1, 2, 2, 80, 77, 1, 1, 0, 0, 81, 0, 78, 18,
    18, 18, 16, 4, 11, 26, 43, 33, 35, 3, 3, 35, 19, 3, 51, 19, 19, 51, 3, 2, 23, 108, 159, 161,
    102, 207, 189, 108, 139, 140, 102, 187, 1, 49, 254, 207, 1, 111, 1, 66, 254, 253, 1, 3, 254,
    195, 0, 0, 1, 0, 5, 0, 0, 2, 33, 2, 177, 0, 8, 0, 29, 64, 26, 6, 3, 0, 3, 0, 1, 1, 76, 2, 1, 1,
    1, 80, 77, 0, 0, 0, 81, 0, 78, 18, 18, 17, 3, 11, 25, 43, 1, 17, 35, 17, 3, 51, 19, 19, 51, 1,
    67, 96, 222, 105, 168, 168, 99, 1, 9, 254, 247, 1, 8, 1, 169, 254, 171, 1, 85, 255, 255, 0, 5,
    0, 0, 2, 33, 3, 143, 0, 34, 0, 62, 0, 0, 0, 3, 0, 254, 1, 169, 0, 0, 0, 1, 0, 30, 0, 0, 1, 221,
    2, 177, 0, 9, 0, 41, 64, 38, 0, 1, 2, 3, 5, 1, 1, 0, 2, 76, 0, 2, 2, 3, 95, 0, 3, 3, 80, 77, 0,
    0, 0, 1, 95, 0, 1, 1, 81, 1, 78, 17, 18, 17, 17, 4, 11, 26, 43, 1, 1, 33, 7, 33, 53, 1, 33, 53,
    33, 1, 221, 254, 171, 1, 85, 11, 254, 76, 1, 88, 254, 204, 1, 155, 2, 100, 253, 237, 81, 76, 2,
    21, 80, 0, 0, 2, 0, 40, 255, 244, 1, 233, 2, 27, 0, 28, 0, 37, 0, 70, 64, 67, 22, 1, 2, 3, 21,
    1, 1, 2, 30, 6, 2, 5, 4, 2, 1, 0, 5, 4, 76, 3, 1, 0, 73, 0, 1, 0, 4, 5, 1, 4, 105, 0, 2, 2, 3,
    97, 0, 3, 3, 89, 77, 6, 1, 5, 5, 0, 97, 0, 0, 0, 87, 0, 78, 29, 29, 29, 37, 29, 36, 38, 35, 35,
    36, 39, 7, 11, 27, 43, 36, 22, 23, 7, 38, 38, 39, 6, 35, 34, 38, 53, 52, 54, 51, 51, 53, 52,
    38, 35, 34, 7, 39, 54, 51, 50, 22, 21, 21, 6, 55, 53, 35, 34, 21, 20, 22, 51, 1, 189, 22, 22,
    21, 41, 50, 12, 53, 104, 78, 90, 121, 111, 81, 54, 56, 58, 84, 23, 98, 84, 93, 92, 137, 45, 69,
    146, 46, 45, 91, 31, 8, 64, 5, 36, 38, 79, 88, 71, 84, 90, 39, 56, 48, 28, 67, 36, 91, 84, 241,
    66, 82, 121, 108, 47, 48, 0, 255, 255, 0, 40, 255, 244, 1, 233, 3, 33, 0, 34, 0, 65, 0, 0, 0,
    3, 0, 253, 1, 150, 0, 0, 255, 255, 0, 40, 255, 244, 1, 233, 3, 29, 0, 34, 0, 65, 0, 0, 0, 3, 1,
    1, 1, 153, 0, 0, 255, 255, 0, 40, 255, 244, 1, 233, 3, 24, 0, 34, 0, 65, 0, 0, 0, 3, 1, 3, 1,
    196, 0, 0, 255, 255, 0, 40, 255, 244, 1, 233, 3, 0, 0, 34, 0, 65, 0, 0, 0, 3, 0, 248, 1, 192,
    0, 0, 255, 255, 0, 40, 255, 244, 1, 233, 3, 33, 0, 34, 0, 65, 0, 0, 0, 3, 0, 251, 1, 160, 0, 0,
    255, 255, 0, 40, 255, 244, 1, 233, 3, 68, 0, 34, 0, 65, 0, 0, 0, 3, 1, 5, 1, 144, 0, 0, 255,
    255, 0, 40, 255, 244, 1, 233, 3, 6, 0, 34, 0, 65, 0, 0, 0, 3, 1, 7, 1, 197, 0, 0, 0, 3, 0, 40,
    255, 244, 3, 24, 2, 27, 0, 40, 0, 47, 0, 59, 0, 183, 75, 176, 38, 80, 88, 64, 21, 31, 1, 5, 6,
    35, 30, 2, 4, 5, 50, 14, 8, 3, 1, 0, 9, 1, 2, 1, 4, 76, 27, 64, 21, 31, 1, 5, 6, 35, 30, 2, 4,
    5, 50, 14, 8, 3, 1, 0, 9, 1, 2, 11, 4, 76, 89, 75, 176, 38, 80, 88, 64, 42, 0, 4, 0, 10, 0, 4,
    10, 105, 0, 9, 0, 0, 1, 9, 0, 103, 8, 1, 5, 5, 6, 97, 7, 1, 6, 6, 89, 77, 12, 11, 2, 1, 1, 2,
    97, 3, 1, 2, 2, 87, 2, 78, 27, 64, 52, 0, 4, 0, 10, 0, 4, 10, 105, 0, 9, 0, 0, 1, 9, 0, 103, 8,
    1, 5, 5, 6, 97, 7, 1, 6, 6, 89, 77, 0, 1, 1, 2, 97, 3, 1, 2, 2, 87, 77, 12, 1, 11, 11, 2, 97,
    3, 1, 2, 2, 87, 2, 78, 89, 64, 22, 48, 48, 48, 59, 48, 58, 55, 52, 47, 46, 37, 34, 35, 35, 36,
    36, 36, 34, 17, 13, 11, 31, 43, 0, 7, 33, 22, 22, 51, 50, 54, 55, 23, 6, 35, 34, 38, 39, 6, 6,
    35, 34, 38, 53, 52, 54, 51, 51, 53, 52, 38, 35, 34, 7, 39, 54, 51, 50, 23, 54, 51, 50, 22, 21,
    39, 52, 38, 35, 34, 7, 51, 4, 54, 55, 38, 53, 53, 35, 34, 21, 20, 22, 51, 3, 24, 2, 254, 176,
    6, 76, 60, 38, 64, 35, 40, 84, 100, 63, 97, 30, 36, 90, 62, 79, 92, 124, 111, 81, 54, 56, 58,
    84, 23, 97, 85, 114, 43, 57, 102, 102, 111, 91, 62, 62, 113, 10, 247, 254, 85, 67, 30, 15, 69,
    146, 46, 45, 1, 0, 24, 87, 82, 22, 24, 55, 66, 50, 47, 52, 45, 88, 71, 84, 90, 39, 56, 48, 28,
    67, 36, 84, 84, 138, 122, 27, 78, 82, 166, 243, 44, 48, 48, 60, 3, 108, 47, 48, 0, 2, 0, 92,
    255, 244, 2, 17, 2, 238, 0, 15, 0, 27, 0, 130, 75, 176, 20, 80, 88, 64, 17, 24, 23, 13, 3, 4,
    3, 8, 1, 0, 4, 2, 76, 12, 11, 2, 2, 74, 27, 64, 17, 24, 23, 13, 3, 4, 3, 8, 1, 1, 4, 2, 76, 12,
    11, 2, 2, 74, 89, 75, 176, 20, 80, 88, 64, 24, 0, 3, 3, 2, 97, 5, 1, 2, 2, 89, 77, 6, 1, 4, 4,
    0, 97, 1, 1, 0, 0, 87, 0, 78, 27, 64, 28, 0, 3, 3, 2, 97, 5, 1, 2, 2, 89, 77, 0, 1, 1, 81, 77,
    6, 1, 4, 4, 0, 97, 0, 0, 0, 87, 0, 78, 89, 64, 19, 16, 16, 0, 0, 16, 27, 16, 26, 22, 20, 0, 15,
    0, 14, 18, 37, 7, 11, 24, 43, 0, 22, 21, 20, 6, 6, 35, 34, 39, 7, 35, 17, 55, 17, 54, 51, 18,
    54, 53, 52, 38, 35, 34, 7, 21, 22, 22, 51, 1, 167, 106, 50, 94, 63, 83, 57, 9, 81, 92, 57, 92,
    28, 69, 64, 59, 70, 53, 21, 61, 34, 2, 27, 145, 130, 82, 125, 69, 70, 58, 2, 227, 11, 254, 223,
    78, 254, 34, 99, 104, 107, 95, 82, 252, 33, 38, 0, 0, 1, 0, 57, 255, 244, 1, 192, 2, 27, 0, 25,
    0, 52, 64, 49, 2, 1, 0, 3, 15, 3, 2, 1, 0, 16, 1, 2, 1, 3, 76, 0, 0, 0, 3, 97, 4, 1, 3, 3, 89,
    77, 0, 1, 1, 2, 97, 0, 2, 2, 87, 2, 78, 0, 0, 0, 25, 0, 24, 36, 36, 37, 5, 11, 25, 43, 0, 22,
    23, 7, 38, 38, 35, 34, 6, 21, 20, 22, 51, 50, 54, 55, 23, 6, 35, 34, 38, 53, 52, 54, 54, 51, 1,
    78, 78, 36, 44, 28, 53, 32, 64, 71, 70, 65, 31, 52, 32, 42, 72, 89, 107, 123, 56, 103, 71, 2,
    27, 27, 30, 58, 20, 19, 102, 100, 100, 95, 19, 21, 60, 58, 144, 127, 84, 126, 70, 0, 0, 1, 0,
    57, 255, 15, 1, 192, 2, 27, 0, 45, 0, 63, 64, 60, 31, 1, 4, 3, 44, 32, 2, 5, 4, 45, 2, 1, 3, 2,
    5, 12, 1, 1, 2, 11, 1, 0, 1, 5, 76, 0, 5, 0, 2, 1, 5, 2, 105, 0, 1, 0, 0, 1, 0, 101, 0, 4, 4,
    3, 97, 0, 3, 3, 89, 4, 78, 36, 37, 39, 20, 36, 39, 6, 11, 28, 43, 4, 7, 21, 22, 22, 21, 20, 6,
    35, 34, 38, 39, 55, 22, 51, 50, 54, 53, 52, 38, 35, 55, 38, 38, 53, 52, 54, 54, 51, 50, 22, 23,
    7, 38, 38, 35, 34, 6, 21, 20, 22, 51, 50, 54, 55, 23, 1, 129, 77, 48, 45, 70, 54, 28, 48, 15,
    25, 30, 33, 23, 27, 42, 47, 11, 89, 100, 56, 103, 71, 47, 78, 36, 44, 28, 53, 32, 64, 71, 70,
    65, 31, 52, 32, 42, 5, 6, 45, 4, 47, 34, 48, 52, 13, 11, 52, 16, 19, 21, 21, 21, 90, 14, 140,
    114, 84, 126, 70, 27, 30, 58, 20, 19, 102, 100, 100, 95, 19, 21, 60, 0, 2, 0, 57, 255, 244, 1,
    242, 2, 238, 0, 16, 0, 29, 0, 96, 64, 17, 15, 1, 3, 2, 20, 19, 3, 3, 4, 3, 2, 76, 16, 0, 2, 2,
    74, 75, 176, 20, 80, 88, 64, 23, 0, 3, 3, 2, 97, 0, 2, 2, 89, 77, 5, 1, 4, 4, 0, 97, 1, 1, 0,
    0, 81, 0, 78, 27, 64, 27, 0, 3, 3, 2, 97, 0, 2, 2, 89, 77, 0, 0, 0, 81, 77, 5, 1, 4, 4, 1, 97,
    0, 1, 1, 87, 1, 78, 89, 64, 13, 17, 17, 17, 29, 17, 28, 40, 37, 35, 17, 6, 11, 26, 43, 1, 17,
    35, 39, 6, 6, 35, 34, 38, 53, 52, 54, 54, 51, 50, 23, 17, 2, 54, 55, 17, 38, 38, 35, 34, 6, 21,
    20, 22, 51, 1, 242, 81, 9, 26, 78, 48, 94, 105, 50, 94, 63, 81, 61, 88, 60, 28, 26, 59, 37, 61,
    67, 62, 58, 2, 227, 253, 29, 73, 40, 45, 148, 125, 81, 126, 71, 65, 1, 20, 253, 79, 39, 39, 1,
    2, 34, 35, 102, 101, 102, 100, 0, 0, 2, 0, 57, 255, 244, 1, 252, 3, 8, 0, 30, 0, 43, 0, 59, 64,
    56, 16, 1, 2, 1, 35, 1, 3, 2, 2, 76, 30, 29, 28, 27, 25, 24, 22, 21, 20, 19, 10, 1, 74, 0, 1,
    0, 2, 3, 1, 2, 105, 4, 1, 3, 3, 0, 97, 0, 0, 0, 87, 0, 78, 31, 31, 31, 43, 31, 42, 39, 37, 38,
    37, 5, 11, 24, 43, 0, 22, 21, 20, 6, 6, 35, 34, 38, 38, 53, 52, 54, 54, 51, 50, 23, 38, 38, 39,
    7, 39, 55, 38, 39, 55, 22, 23, 55, 23, 7, 2, 54, 53, 52, 39, 38, 38, 35, 34, 21, 20, 22, 51, 1,
    176, 76, 58, 104, 68, 62, 101, 58, 45, 91, 65, 91, 56, 12, 57, 50, 72, 63, 74, 52, 61, 20, 85,
    64, 70, 54, 63, 2, 75, 2, 26, 69, 46, 121, 68, 58, 2, 84, 191, 140, 83, 125, 69, 58, 112, 77,
    62, 110, 68, 67, 63, 97, 39, 70, 32, 75, 24, 12, 70, 17, 31, 74, 47, 65, 253, 165, 106, 99, 21,
    38, 39, 39, 164, 86, 92, 0, 0, 2, 0, 57, 255, 244, 1, 237, 2, 27, 0, 21, 0, 28, 0, 51, 64, 48,
    8, 1, 1, 0, 9, 1, 2, 1, 2, 76, 0, 5, 0, 0, 1, 5, 0, 103, 0, 4, 4, 3, 97, 0, 3, 3, 89, 77, 0, 1,
    1, 2, 97, 0, 2, 2, 87, 2, 78, 17, 37, 37, 36, 34, 17, 6, 11, 28, 43, 0, 7, 33, 22, 22, 51, 50,
    54, 55, 23, 6, 35, 34, 38, 53, 52, 54, 54, 51, 50, 22, 21, 39, 52, 38, 35, 34, 7, 51, 1, 237,
    2, 254, 176, 6, 76, 60, 38, 64, 35, 40, 84, 100, 110, 123, 53, 99, 67, 105, 112, 91, 62, 62,
    113, 10, 247, 1, 0, 24, 87, 82, 22, 24, 55, 66, 144, 126, 82, 127, 72, 138, 122, 27, 78, 82,
    166, 0, 255, 255, 0, 57, 255, 244, 1, 237, 3, 33, 0, 34, 0, 79, 0, 0, 0, 3, 0, 253, 1, 173, 0,
    0, 255, 255, 0, 57, 255, 244, 1, 237, 3, 29, 0, 34, 0, 79, 0, 0, 0, 3, 1, 1, 1, 176, 0, 0, 255,
    255, 0, 57, 255, 244, 1, 237, 3, 24, 0, 34, 0, 79, 0, 0, 0, 3, 1, 3, 1, 219, 0, 0, 255, 255, 0,
    57, 255, 244, 1, 237, 3, 0, 0, 34, 0, 79, 0, 0, 0, 3, 0, 248, 1, 215, 0, 0, 255, 255, 0, 57,
    255, 244, 1, 237, 3, 33, 0, 34, 0, 79, 0, 0, 0, 3, 0, 251, 1, 183, 0, 0, 0, 1, 0, 10, 0, 0, 1,
    139, 2, 238, 0, 22, 0, 97, 64, 10, 19, 1, 6, 5, 20, 1, 0, 6, 2, 76, 75, 176, 25, 80, 88, 64,
    29, 7, 1, 6, 6, 5, 97, 0, 5, 5, 82, 77, 3, 1, 1, 1, 0, 95, 4, 1, 0, 0, 83, 77, 0, 2, 2, 81, 2,
    78, 27, 64, 27, 0, 5, 7, 1, 6, 0, 5, 6, 105, 3, 1, 1, 1, 0, 95, 4, 1, 0, 0, 83, 77, 0, 2, 2,
    81, 2, 78, 89, 64, 15, 0, 0, 0, 22, 0, 21, 35, 17, 17, 17, 17, 19, 8, 11, 28, 43, 18, 6, 21,
    21, 51, 7, 35, 17, 35, 17, 35, 53, 51, 53, 52, 54, 51, 50, 22, 23, 7, 38, 35, 232, 36, 128, 10,
    118, 92, 94, 94, 87, 78, 36, 57, 33, 29, 45, 47, 2, 164, 37, 39, 73, 71, 254, 56, 1, 200, 71,
    72, 68, 83, 13, 14, 67, 20, 0, 1, 0, 10, 0, 0, 1, 94, 2, 238, 0, 21, 0, 55, 64, 52, 18, 1, 6,
    5, 19, 1, 0, 6, 2, 76, 0, 5, 7, 1, 6, 0, 5, 6, 105, 3, 1, 1, 1, 0, 95, 4, 1, 0, 0, 52, 77, 0,
    2, 2, 51, 2, 78, 0, 0, 0, 21, 0, 20, 35, 17, 17, 17, 17, 19, 8, 9, 28, 43, 18, 6, 21, 21, 51,
    7, 35, 17, 35, 17, 35, 53, 51, 53, 52, 54, 51, 50, 23, 7, 38, 35, 232, 36, 108, 10, 98, 92, 94,
    94, 87, 78, 42, 39, 19, 28, 29, 2, 164, 37, 39, 73, 71, 254, 56, 1, 200, 71, 72, 68, 83, 11,
    71, 8, 0, 0, 2, 0, 25, 255, 43, 2, 8, 2, 74, 0, 56, 0, 67, 0, 155, 64, 11, 45, 10, 2, 1, 8, 1,
    76, 56, 1, 7, 74, 75, 176, 31, 80, 88, 64, 56, 0, 0, 7, 9, 7, 0, 9, 128, 0, 4, 6, 5, 6, 4, 5,
    128, 0, 8, 0, 1, 2, 8, 1, 105, 10, 1, 9, 9, 7, 97, 0, 7, 7, 89, 77, 0, 2, 2, 6, 95, 0, 6, 6,
    81, 77, 0, 5, 5, 3, 97, 0, 3, 3, 85, 3, 78, 27, 64, 54, 0, 0, 7, 9, 7, 0, 9, 128, 0, 4, 6, 5,
    6, 4, 5, 128, 0, 8, 0, 1, 2, 8, 1, 105, 0, 2, 0, 6, 4, 2, 6, 103, 10, 1, 9, 9, 7, 97, 0, 7, 7,
    89, 77, 0, 5, 5, 3, 97, 0, 3, 3, 85, 3, 78, 89, 64, 18, 57, 57, 57, 67, 57, 66, 40, 43, 52, 35,
    19, 37, 53, 36, 18, 11, 11, 31, 43, 1, 6, 6, 35, 22, 21, 20, 6, 35, 34, 39, 6, 6, 21, 20, 51,
    51, 50, 22, 22, 21, 20, 6, 35, 34, 38, 38, 53, 51, 20, 22, 22, 51, 50, 54, 53, 52, 38, 35, 35,
    34, 38, 53, 52, 54, 55, 38, 38, 53, 52, 54, 54, 51, 22, 54, 54, 55, 4, 6, 21, 20, 22, 51, 50,
    54, 53, 52, 35, 2, 8, 30, 72, 52, 93, 108, 93, 36, 31, 12, 14, 69, 84, 53, 82, 45, 126, 121,
    85, 99, 42, 83, 24, 62, 57, 83, 71, 56, 50, 83, 67, 69, 30, 28, 46, 43, 53, 93, 57, 62, 84, 55,
    40, 254, 219, 57, 58, 53, 54, 57, 113, 1, 247, 10, 6, 42, 91, 79, 100, 10, 8, 27, 14, 43, 38,
    66, 42, 77, 83, 35, 70, 55, 32, 37, 19, 41, 41, 37, 38, 57, 43, 26, 48, 19, 24, 71, 51, 53, 84,
    47, 1, 11, 19, 18, 113, 65, 53, 54, 65, 63, 57, 117, 0, 1, 0, 92, 0, 0, 1, 237, 2, 236, 0, 18,
    0, 45, 64, 42, 16, 11, 2, 0, 1, 1, 76, 15, 14, 2, 3, 74, 0, 1, 1, 3, 97, 4, 1, 3, 3, 89, 77, 2,
    1, 0, 0, 81, 0, 78, 0, 0, 0, 18, 0, 17, 19, 35, 19, 5, 11, 25, 43, 0, 22, 21, 17, 35, 17, 52,
    38, 35, 34, 6, 7, 17, 35, 17, 55, 17, 54, 51, 1, 156, 81, 92, 43, 41, 41, 64, 28, 92, 92, 62,
    94, 2, 27, 86, 75, 254, 134, 1, 109, 56, 46, 48, 44, 254, 137, 2, 226, 10, 254, 218, 85, 0, 0,
    2, 0, 73, 0, 0, 0, 202, 3, 12, 0, 11, 0, 15, 0, 70, 75, 176, 25, 80, 88, 64, 22, 0, 0, 0, 1,
    97, 4, 1, 1, 1, 88, 77, 0, 3, 3, 83, 77, 0, 2, 2, 81, 2, 78, 27, 64, 20, 4, 1, 1, 0, 0, 3, 1,
    0, 105, 0, 3, 3, 83, 77, 0, 2, 2, 81, 2, 78, 89, 64, 14, 0, 0, 15, 14, 13, 12, 0, 11, 0, 10,
    36, 5, 11, 23, 43, 18, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51, 19, 35, 17, 51, 166, 36, 36,
    29, 28, 36, 36, 28, 47, 92, 92, 3, 12, 36, 27, 27, 35, 35, 27, 27, 36, 252, 244, 2, 15, 0, 0,
    1, 0, 92, 0, 0, 0, 184, 2, 15, 0, 3, 0, 19, 64, 16, 0, 1, 1, 83, 77, 0, 0, 0, 81, 0, 78, 17,
    16, 2, 11, 24, 43, 51, 35, 17, 51, 184, 92, 92, 2, 15, 255, 255, 0, 18, 0, 0, 1, 2, 3, 33, 0,
    34, 0, 90, 0, 0, 0, 3, 0, 253, 1, 32, 0, 0, 255, 255, 0, 85, 0, 0, 1, 5, 3, 29, 0, 34, 0, 90,
    0, 0, 0, 3, 1, 1, 1, 35, 0, 0, 255, 255, 255, 228, 0, 0, 1, 48, 3, 24, 0, 34, 0, 90, 0, 0, 0,
    3, 1, 3, 1, 78, 0, 0, 255, 255, 255, 231, 0, 0, 1, 44, 3, 0, 0, 34, 0, 90, 0, 0, 0, 3, 0, 248,
    1, 74, 0, 0, 255, 255, 0, 73, 0, 0, 0, 202, 3, 12, 0, 34, 0, 90, 0, 0, 0, 3, 0, 250, 0, 232, 0,
    0, 255, 255, 0, 28, 0, 0, 1, 12, 3, 33, 0, 34, 0, 90, 0, 0, 0, 3, 0, 251, 1, 42, 0, 0, 255,
    255, 255, 247, 255, 44, 0, 204, 3, 12, 0, 34, 0, 98, 0, 0, 0, 3, 0, 250, 0, 234, 0, 0, 0, 1,
    255, 247, 255, 44, 0, 185, 2, 15, 0, 11, 0, 18, 64, 15, 5, 4, 2, 0, 73, 0, 0, 0, 83, 0, 78, 26,
    1, 11, 23, 43, 55, 20, 6, 6, 7, 39, 62, 2, 53, 17, 51, 185, 36, 69, 62, 27, 39, 42, 21, 92, 32,
    73, 88, 55, 28, 67, 18, 35, 63, 55, 1, 245, 0, 2, 0, 92, 0, 0, 1, 253, 2, 238, 0, 3, 0, 9, 0,
    32, 64, 29, 7, 1, 0, 2, 1, 76, 3, 2, 2, 2, 74, 0, 2, 2, 83, 77, 1, 1, 0, 0, 81, 0, 78, 18, 20,
    16, 3, 11, 25, 43, 51, 35, 17, 55, 19, 19, 35, 3, 55, 51, 184, 92, 92, 109, 216, 110, 209, 194,
    103, 2, 227, 11, 254, 56, 254, 218, 1, 32, 239, 0, 0, 1, 0, 86, 255, 244, 1, 13, 2, 238, 0, 13,
    0, 37, 64, 34, 11, 1, 1, 0, 1, 76, 10, 4, 3, 3, 0, 74, 0, 0, 0, 1, 97, 2, 1, 1, 1, 87, 1, 78,
    0, 0, 0, 13, 0, 12, 39, 3, 11, 23, 43, 22, 38, 53, 17, 55, 17, 20, 22, 51, 50, 55, 23, 6, 35,
    145, 59, 92, 15, 18, 19, 15, 24, 33, 40, 12, 61, 55, 2, 123, 11, 253, 124, 21, 21, 6, 64, 18,
    255, 255, 0, 86, 255, 244, 1, 106, 2, 238, 0, 34, 0, 100, 0, 0, 1, 7, 0, 250, 1, 136, 254, 172,
    0, 9, 177, 1, 1, 184, 254, 172, 176, 53, 43, 0, 0, 1, 0, 92, 0, 0, 2, 252, 2, 27, 0, 31, 0, 89,
    64, 9, 28, 23, 18, 10, 4, 0, 1, 1, 76, 75, 176, 20, 80, 88, 64, 22, 3, 1, 1, 1, 5, 97, 8, 7, 6,
    3, 5, 5, 83, 77, 4, 2, 2, 0, 0, 81, 0, 78, 27, 64, 26, 0, 5, 5, 83, 77, 3, 1, 1, 1, 6, 97, 8,
    7, 2, 6, 6, 89, 77, 4, 2, 2, 0, 0, 81, 0, 78, 89, 64, 16, 0, 0, 0, 31, 0, 30, 34, 17, 19, 34,
    19, 34, 19, 9, 11, 29, 43, 0, 22, 21, 17, 35, 17, 52, 35, 34, 6, 7, 17, 35, 17, 52, 35, 34, 6,
    7, 17, 35, 17, 51, 23, 54, 51, 50, 22, 23, 54, 54, 51, 2, 174, 78, 92, 74, 39, 54, 31, 92, 74,
    40, 54, 30, 92, 79, 8, 59, 93, 49, 69, 15, 31, 75, 51, 2, 27, 87, 74, 254, 134, 1, 109, 102,
    45, 48, 254, 138, 1, 109, 102, 46, 47, 254, 138, 2, 15, 77, 89, 50, 45, 46, 49, 0, 0, 1, 0, 92,
    0, 0, 1, 237, 2, 27, 0, 19, 0, 77, 182, 16, 11, 2, 0, 1, 1, 76, 75, 176, 20, 80, 88, 64, 19, 0,
    1, 1, 3, 97, 5, 4, 2, 3, 3, 83, 77, 2, 1, 0, 0, 81, 0, 78, 27, 64, 23, 0, 3, 3, 83, 77, 0, 1,
    1, 4, 97, 5, 1, 4, 4, 89, 77, 2, 1, 0, 0, 81, 0, 78, 89, 64, 13, 0, 0, 0, 19, 0, 18, 17, 19,
    35, 19, 6, 11, 26, 43, 0, 22, 21, 17, 35, 17, 52, 38, 35, 34, 6, 7, 17, 35, 17, 51, 23, 54, 54,
    51, 1, 156, 81, 92, 42, 41, 42, 64, 28, 92, 79, 8, 28, 83, 50, 2, 27, 86, 75, 254, 134, 1, 109,
    56, 46, 48, 45, 254, 138, 2, 15, 78, 42, 48, 0, 255, 255, 0, 92, 0, 0, 1, 237, 3, 6, 0, 34, 0,
    103, 0, 0, 0, 3, 1, 7, 1, 236, 0, 0, 0, 2, 0, 57, 255, 244, 2, 15, 2, 27, 0, 13, 0, 21, 0, 44,
    64, 41, 5, 1, 3, 3, 1, 97, 4, 1, 1, 1, 89, 77, 0, 2, 2, 0, 97, 0, 0, 0, 87, 0, 78, 14, 14, 0,
    0, 14, 21, 14, 20, 18, 16, 0, 13, 0, 12, 37, 6, 11, 23, 43, 0, 22, 21, 20, 6, 6, 35, 34, 38,
    53, 52, 54, 54, 51, 6, 21, 20, 51, 50, 53, 52, 35, 1, 148, 123, 56, 106, 73, 111, 124, 56, 106,
    74, 137, 136, 136, 135, 2, 27, 148, 127, 82, 125, 69, 148, 127, 82, 125, 69, 74, 202, 201, 202,
    201, 255, 255, 0, 57, 255, 244, 2, 15, 3, 33, 0, 34, 0, 105, 0, 0, 0, 3, 0, 253, 1, 186, 0, 0,
    255, 255, 0, 57, 255, 244, 2, 15, 3, 29, 0, 34, 0, 105, 0, 0, 0, 3, 1, 1, 1, 189, 0, 0, 255,
    255, 0, 57, 255, 244, 2, 15, 3, 29, 0, 34, 0, 105, 0, 0, 0, 3, 1, 2, 1, 189, 0, 0, 255, 255, 0,
    57, 255, 244, 2, 15, 3, 24, 0, 34, 0, 105, 0, 0, 0, 3, 1, 3, 1, 232, 0, 0, 255, 255, 0, 57,
    255, 244, 2, 15, 3, 0, 0, 34, 0, 105, 0, 0, 0, 3, 0, 248, 1, 228, 0, 0, 255, 255, 0, 57, 255,
    244, 2, 15, 3, 33, 0, 34, 0, 105, 0, 0, 0, 3, 0, 251, 1, 196, 0, 0, 0, 3, 0, 57, 255, 126, 2,
    15, 2, 144, 0, 23, 0, 30, 0, 38, 0, 70, 64, 67, 23, 1, 2, 1, 36, 35, 28, 27, 4, 3, 2, 11, 1, 0,
    3, 3, 76, 22, 21, 2, 1, 74, 10, 9, 2, 0, 73, 4, 1, 2, 2, 1, 97, 0, 1, 1, 89, 77, 5, 1, 3, 3, 0,
    97, 0, 0, 0, 87, 0, 78, 31, 31, 24, 24, 31, 38, 31, 37, 24, 30, 24, 29, 42, 37, 6, 11, 24, 43,
    0, 22, 21, 20, 6, 6, 35, 34, 39, 7, 39, 55, 38, 38, 53, 52, 54, 54, 51, 50, 23, 55, 23, 7, 4,
    21, 20, 23, 19, 38, 35, 18, 53, 52, 38, 39, 3, 22, 51, 1, 214, 57, 56, 106, 73, 24, 27, 39, 75,
    42, 54, 58, 56, 106, 74, 24, 27, 39, 75, 42, 254, 252, 48, 124, 17, 18, 135, 23, 24, 123, 15,
    19, 1, 219, 125, 86, 82, 125, 69, 5, 123, 22, 127, 33, 126, 85, 82, 125, 69, 5, 122, 22, 126,
    43, 202, 129, 45, 1, 117, 3, 254, 109, 202, 67, 84, 22, 254, 140, 3, 0, 255, 255, 0, 57, 255,
    244, 2, 15, 3, 6, 0, 34, 0, 105, 0, 0, 0, 3, 1, 7, 1, 233, 0, 0, 0, 2, 0, 92, 255, 43, 2, 17,
    2, 27, 0, 15, 0, 26, 0, 104, 64, 17, 23, 22, 12, 3, 4, 3, 7, 1, 0, 4, 2, 76, 9, 8, 2, 0, 73,
    75, 176, 20, 80, 88, 64, 24, 0, 3, 3, 1, 97, 5, 2, 2, 1, 1, 83, 77, 6, 1, 4, 4, 0, 97, 0, 0, 0,
    87, 0, 78, 27, 64, 28, 0, 1, 1, 83, 77, 0, 3, 3, 2, 97, 5, 1, 2, 2, 89, 77, 6, 1, 4, 4, 0, 97,
    0, 0, 0, 87, 0, 78, 89, 64, 19, 16, 16, 0, 0, 16, 26, 16, 25, 20, 18, 0, 15, 0, 14, 20, 36, 7,
    11, 24, 43, 0, 22, 21, 20, 6, 35, 34, 39, 21, 7, 17, 51, 23, 54, 54, 51, 18, 53, 52, 35, 34, 6,
    7, 17, 22, 22, 51, 1, 179, 94, 108, 99, 88, 50, 92, 79, 7, 29, 82, 45, 96, 119, 39, 64, 24, 20,
    60, 36, 2, 27, 144, 131, 124, 152, 60, 250, 11, 2, 228, 71, 40, 43, 254, 36, 201, 202, 46, 36,
    254, 255, 31, 33, 0, 2, 0, 92, 255, 43, 2, 17, 2, 238, 0, 15, 0, 26, 0, 66, 64, 63, 23, 22, 12,
    3, 3, 2, 7, 1, 0, 3, 2, 76, 11, 10, 2, 1, 74, 9, 8, 2, 0, 73, 0, 2, 2, 1, 97, 4, 1, 1, 1, 89,
    77, 5, 1, 3, 3, 0, 97, 0, 0, 0, 87, 0, 78, 16, 16, 0, 0, 16, 26, 16, 25, 20, 18, 0, 15, 0, 14,
    36, 6, 11, 23, 43, 0, 22, 21, 20, 6, 35, 34, 39, 21, 7, 17, 55, 17, 54, 54, 51, 18, 53, 52, 35,
    34, 6, 7, 17, 22, 22, 51, 1, 179, 94, 108, 99, 88, 50, 92, 92, 28, 78, 44, 96, 119, 39, 64, 24,
    20, 60, 36, 2, 27, 144, 131, 124, 152, 60, 246, 15, 3, 184, 11, 254, 225, 37, 39, 254, 36, 201,
    202, 46, 36, 254, 255, 31, 33, 0, 0, 2, 0, 57, 255, 43, 1, 242, 2, 27, 0, 16, 0, 29, 0, 130,
    75, 176, 20, 80, 88, 64, 17, 15, 1, 3, 1, 20, 19, 3, 3, 4, 3, 2, 76, 2, 1, 2, 0, 73, 27, 64,
    17, 15, 1, 3, 2, 20, 19, 3, 3, 4, 3, 2, 76, 2, 1, 2, 0, 73, 89, 75, 176, 20, 80, 88, 64, 24, 0,
    3, 3, 1, 97, 5, 2, 2, 1, 1, 89, 77, 6, 1, 4, 4, 0, 97, 0, 0, 0, 87, 0, 78, 27, 64, 28, 5, 1, 2,
    2, 83, 77, 0, 3, 3, 1, 97, 0, 1, 1, 89, 77, 6, 1, 4, 4, 0, 97, 0, 0, 0, 87, 0, 78, 89, 64, 19,
    17, 17, 0, 0, 17, 29, 17, 28, 24, 22, 0, 16, 0, 16, 37, 37, 7, 11, 24, 43, 1, 17, 39, 17, 6, 6,
    35, 34, 38, 53, 52, 54, 54, 51, 50, 23, 55, 2, 54, 55, 17, 38, 38, 35, 34, 6, 21, 20, 22, 51,
    1, 242, 92, 26, 77, 47, 94, 105, 50, 94, 63, 84, 64, 7, 101, 60, 28, 26, 59, 37, 61, 67, 62,
    58, 2, 15, 253, 28, 11, 1, 16, 39, 43, 148, 125, 81, 126, 71, 71, 59, 254, 46, 39, 39, 1, 2,
    34, 35, 102, 101, 102, 100, 0, 1, 0, 92, 0, 0, 1, 117, 2, 27, 0, 15, 0, 101, 75, 176, 20, 80,
    88, 64, 12, 12, 7, 2, 3, 1, 0, 1, 76, 1, 1, 2, 74, 27, 64, 12, 1, 1, 2, 3, 12, 7, 2, 3, 1, 0,
    2, 76, 89, 75, 176, 20, 80, 88, 64, 18, 0, 0, 0, 2, 97, 4, 3, 2, 2, 2, 83, 77, 0, 1, 1, 81, 1,
    78, 27, 64, 22, 0, 2, 2, 83, 77, 0, 0, 0, 3, 97, 4, 1, 3, 3, 89, 77, 0, 1, 1, 81, 1, 78, 89,
    64, 12, 0, 0, 0, 15, 0, 14, 17, 19, 35, 5, 11, 25, 43, 0, 23, 7, 38, 35, 34, 6, 7, 17, 35, 17,
    51, 23, 54, 54, 51, 1, 93, 24, 17, 24, 22, 49, 60, 17, 92, 79, 9, 21, 72, 48, 2, 27, 6, 90, 6,
    72, 76, 254, 211, 2, 15, 107, 59, 60, 0, 1, 0, 25, 255, 244, 1, 176, 2, 27, 0, 37, 0, 52, 64,
    49, 2, 1, 0, 3, 21, 3, 2, 2, 0, 20, 1, 1, 2, 3, 76, 0, 0, 0, 3, 97, 4, 1, 3, 3, 89, 77, 0, 2,
    2, 1, 97, 0, 1, 1, 87, 1, 78, 0, 0, 0, 37, 0, 36, 35, 42, 37, 5, 11, 25, 43, 0, 22, 23, 7, 38,
    38, 35, 34, 6, 21, 20, 22, 23, 22, 22, 21, 20, 6, 35, 34, 39, 55, 22, 51, 50, 54, 53, 52, 38,
    38, 39, 38, 38, 53, 52, 54, 54, 51, 1, 36, 86, 39, 39, 36, 65, 36, 45, 52, 49, 64, 88, 87, 121,
    87, 120, 79, 49, 67, 81, 52, 61, 22, 54, 52, 84, 75, 49, 87, 54, 2, 27, 30, 30, 58, 23, 22, 37,
    32, 32, 36, 17, 22, 76, 66, 78, 82, 69, 56, 51, 43, 37, 27, 33, 25, 14, 22, 74, 57, 41, 67, 37,
    0, 0, 1, 0, 92, 255, 244, 2, 38, 2, 238, 0, 51, 0, 146, 75, 176, 20, 80, 88, 64, 10, 23, 1, 1,
    2, 22, 1, 0, 1, 2, 76, 27, 64, 10, 23, 1, 1, 2, 22, 1, 3, 1, 2, 76, 89, 75, 176, 20, 80, 88,
    64, 23, 0, 2, 2, 4, 97, 5, 1, 4, 4, 82, 77, 0, 1, 1, 0, 97, 3, 1, 0, 0, 87, 0, 78, 27, 75, 176,
    25, 80, 88, 64, 27, 0, 2, 2, 4, 97, 5, 1, 4, 4, 82, 77, 0, 3, 3, 81, 77, 0, 1, 1, 0, 97, 0, 0,
    0, 87, 0, 78, 27, 64, 25, 5, 1, 4, 0, 2, 1, 4, 2, 105, 0, 3, 3, 81, 77, 0, 1, 1, 0, 97, 0, 0,
    0, 87, 0, 78, 89, 89, 64, 17, 0, 0, 0, 51, 0, 50, 47, 46, 44, 42, 26, 24, 21, 19, 6, 11, 22,
    43, 0, 22, 22, 21, 20, 6, 7, 6, 6, 21, 20, 22, 23, 30, 2, 21, 20, 6, 6, 35, 34, 39, 55, 22, 51,
    50, 54, 53, 52, 38, 39, 38, 38, 53, 52, 54, 55, 54, 54, 53, 52, 38, 35, 34, 21, 17, 35, 17, 52,
    54, 51, 1, 92, 81, 44, 34, 32, 24, 21, 34, 35, 38, 47, 34, 49, 82, 47, 59, 43, 27, 26, 40, 42,
    51, 47, 46, 43, 45, 28, 29, 27, 26, 53, 40, 108, 92, 105, 96, 2, 238, 38, 65, 40, 41, 48, 26,
    20, 26, 19, 23, 34, 24, 26, 42, 68, 48, 52, 79, 43, 23, 64, 13, 52, 49, 45, 56, 33, 31, 52, 40,
    33, 38, 24, 22, 36, 29, 37, 39, 139, 253, 229, 2, 27, 100, 111, 0, 0, 1, 0, 9, 255, 244, 1,
    105, 2, 145, 0, 21, 0, 46, 64, 43, 21, 1, 5, 1, 1, 76, 11, 10, 2, 2, 74, 4, 1, 1, 1, 2, 95, 3,
    1, 2, 2, 83, 77, 0, 5, 5, 0, 97, 0, 0, 0, 87, 0, 78, 35, 17, 19, 17, 19, 33, 6, 11, 28, 43, 37,
    6, 35, 34, 38, 53, 17, 35, 53, 51, 53, 55, 21, 51, 7, 35, 17, 20, 22, 51, 50, 55, 1, 105, 52,
    66, 67, 75, 92, 92, 92, 125, 10, 115, 29, 34, 31, 39, 24, 36, 77, 73, 1, 62, 71, 119, 11, 130,
    71, 254, 198, 41, 37, 21, 0, 1, 0, 86, 255, 244, 1, 227, 2, 15, 0, 18, 0, 69, 182, 16, 2, 2, 3,
    2, 1, 76, 75, 176, 20, 80, 88, 64, 18, 4, 1, 2, 2, 83, 77, 0, 3, 3, 0, 98, 1, 1, 0, 0, 81, 0,
    78, 27, 64, 22, 4, 1, 2, 2, 83, 77, 0, 0, 0, 81, 77, 0, 3, 3, 1, 98, 0, 1, 1, 87, 1, 78, 89,
    183, 18, 35, 19, 35, 16, 5, 11, 27, 43, 33, 35, 39, 6, 6, 35, 34, 38, 53, 17, 51, 17, 20, 22,
    51, 50, 55, 17, 51, 1, 227, 79, 7, 30, 78, 56, 69, 78, 92, 38, 43, 77, 55, 92, 82, 49, 45, 84,
    77, 1, 122, 254, 144, 54, 45, 91, 1, 120, 0, 255, 255, 0, 86, 255, 244, 1, 227, 3, 33, 0, 34,
    0, 121, 0, 0, 0, 3, 0, 253, 1, 179, 0, 0, 255, 255, 0, 86, 255, 244, 1, 227, 3, 29, 0, 34, 0,
    121, 0, 0, 0, 3, 1, 1, 1, 182, 0, 0, 255, 255, 0, 86, 255, 244, 1, 227, 3, 24, 0, 34, 0, 121,
    0, 0, 0, 3, 1, 3, 1, 225, 0, 0, 255, 255, 0, 86, 255, 244, 1, 227, 3, 0, 0, 34, 0, 121, 0, 0,
    0, 3, 0, 248, 1, 221, 0, 0, 255, 255, 0, 86, 255, 244, 1, 227, 3, 33, 0, 34, 0, 121, 0, 0, 0,
    3, 0, 251, 1, 189, 0, 0, 0, 1, 0, 10, 0, 0, 1, 226, 2, 15, 0, 6, 0, 27, 64, 24, 4, 1, 0, 1, 1,
    76, 2, 1, 1, 1, 83, 77, 0, 0, 0, 81, 0, 78, 18, 17, 16, 3, 11, 25, 43, 33, 35, 3, 51, 19, 19,
    51, 1, 47, 111, 182, 100, 138, 137, 97, 2, 15, 254, 67, 1, 189, 0, 1, 0, 20, 0, 0, 2, 185, 2,
    15, 0, 12, 0, 33, 64, 30, 10, 7, 2, 3, 0, 2, 1, 76, 4, 3, 2, 2, 2, 83, 77, 1, 1, 0, 0, 81, 0,
    78, 18, 18, 17, 18, 16, 5, 11, 27, 43, 33, 35, 3, 3, 35, 3, 51, 19, 19, 51, 19, 19, 51, 2, 65,
    125, 92, 95, 122, 123, 92, 95, 104, 103, 99, 96, 88, 1, 188, 254, 68, 2, 15, 254, 49, 1, 207,
    254, 49, 1, 207, 0, 1, 0, 5, 0, 0, 1, 224, 2, 15, 0, 11, 0, 32, 64, 29, 11, 8, 5, 2, 4, 0, 2,
    1, 76, 3, 1, 2, 2, 83, 77, 1, 1, 0, 0, 81, 0, 78, 18, 18, 18, 16, 4, 11, 26, 43, 33, 35, 39, 7,
    35, 19, 39, 51, 23, 55, 51, 7, 1, 224, 111, 129, 131, 104, 184, 163, 108, 110, 111, 104, 162,
    223, 223, 1, 22, 249, 193, 193, 245, 0, 0, 1, 0, 10, 255, 43, 1, 226, 2, 15, 0, 14, 0, 31, 64,
    28, 12, 1, 0, 1, 1, 76, 3, 1, 0, 73, 2, 1, 1, 1, 83, 77, 0, 0, 0, 81, 0, 78, 18, 17, 24, 3, 11,
    25, 43, 5, 6, 6, 7, 39, 62, 2, 55, 35, 3, 51, 19, 19, 51, 1, 50, 31, 111, 103, 10, 52, 62, 37,
    16, 31, 177, 98, 141, 138, 95, 3, 92, 107, 11, 72, 9, 34, 53, 45, 2, 15, 254, 52, 1, 204, 255,
    255, 0, 10, 255, 43, 1, 226, 3, 33, 0, 34, 0, 130, 0, 0, 0, 3, 0, 253, 1, 140, 0, 0, 255, 255,
    0, 10, 255, 43, 1, 226, 3, 0, 0, 34, 0, 130, 0, 0, 0, 3, 0, 248, 1, 182, 0, 0, 0, 1, 0, 25, 0,
    0, 1, 151, 2, 15, 0, 9, 0, 41, 64, 38, 0, 1, 2, 3, 5, 1, 1, 0, 2, 76, 0, 2, 2, 3, 95, 0, 3, 3,
    83, 77, 0, 0, 0, 1, 95, 0, 1, 1, 81, 1, 78, 17, 18, 17, 17, 4, 11, 26, 43, 1, 1, 33, 7, 33, 53,
    1, 35, 53, 33, 1, 148, 254, 237, 1, 22, 11, 254, 141, 1, 18, 251, 1, 100, 1, 201, 254, 132, 77,
    69, 1, 124, 78, 0, 2, 0, 10, 0, 0, 2, 158, 2, 238, 0, 31, 0, 42, 0, 141, 75, 176, 23, 80, 88,
    64, 12, 28, 23, 2, 9, 7, 34, 29, 2, 0, 9, 2, 76, 27, 64, 12, 28, 23, 2, 9, 7, 34, 29, 2, 0, 10,
    2, 76, 89, 75, 176, 23, 80, 88, 64, 32, 8, 1, 7, 10, 12, 2, 9, 0, 7, 9, 105, 5, 3, 2, 1, 1, 0,
    95, 11, 6, 2, 0, 0, 52, 77, 4, 1, 2, 2, 51, 2, 78, 27, 64, 38, 0, 8, 12, 1, 9, 10, 8, 9, 105,
    0, 7, 0, 10, 0, 7, 10, 105, 5, 3, 2, 1, 1, 0, 95, 11, 6, 2, 0, 0, 52, 77, 4, 1, 2, 2, 51, 2,
    78, 89, 64, 22, 0, 0, 42, 41, 38, 36, 0, 31, 0, 30, 35, 35, 17, 17, 17, 17, 17, 17, 19, 13, 9,
    31, 43, 0, 6, 21, 21, 51, 7, 35, 17, 35, 17, 35, 17, 35, 17, 35, 53, 51, 53, 52, 54, 51, 50,
    22, 23, 54, 51, 50, 22, 23, 7, 38, 35, 7, 52, 55, 38, 38, 35, 34, 6, 21, 21, 51, 1, 251, 36,
    128, 10, 118, 92, 193, 92, 84, 84, 89, 85, 41, 68, 42, 45, 80, 36, 57, 33, 29, 45, 47, 170, 6,
    30, 51, 30, 49, 39, 193, 2, 164, 37, 39, 73, 71, 254, 56, 1, 200, 254, 56, 1, 200, 71, 62, 69,
    82, 16, 19, 45, 13, 14, 67, 20, 77, 25, 21, 11, 10, 36, 40, 63, 0, 0, 2, 0, 10, 0, 0, 2, 253,
    2, 238, 0, 33, 0, 44, 0, 192, 75, 176, 27, 80, 88, 64, 12, 26, 21, 2, 9, 7, 36, 27, 2, 6, 9, 2,
    76, 27, 64, 12, 26, 21, 2, 9, 7, 36, 27, 2, 6, 11, 2, 76, 89, 75, 176, 23, 80, 88, 64, 33, 8,
    1, 7, 11, 1, 9, 6, 7, 9, 105, 5, 3, 2, 1, 1, 6, 95, 12, 13, 10, 3, 6, 6, 52, 77, 4, 2, 2, 0, 0,
    51, 0, 78, 27, 75, 176, 27, 80, 88, 64, 38, 0, 8, 7, 9, 8, 89, 0, 7, 11, 1, 9, 6, 7, 9, 105, 5,
    3, 2, 1, 1, 6, 95, 12, 13, 10, 3, 6, 6, 52, 77, 4, 2, 2, 0, 0, 51, 0, 78, 27, 64, 39, 0, 8, 0,
    9, 11, 8, 9, 105, 0, 7, 0, 11, 6, 7, 11, 105, 5, 3, 2, 1, 1, 6, 95, 12, 13, 10, 3, 6, 6, 52,
    77, 4, 2, 2, 0, 0, 51, 0, 78, 89, 89, 64, 24, 0, 0, 44, 43, 40, 38, 0, 33, 0, 33, 30, 28, 35,
    35, 17, 17, 17, 17, 17, 17, 17, 14, 9, 31, 43, 1, 17, 35, 17, 35, 17, 35, 17, 35, 17, 35, 17,
    35, 53, 51, 53, 52, 54, 51, 50, 22, 23, 54, 51, 50, 22, 23, 7, 38, 35, 34, 6, 21, 21, 39, 52,
    55, 38, 38, 35, 34, 6, 21, 21, 51, 2, 253, 92, 202, 92, 193, 92, 84, 84, 89, 85, 41, 68, 43,
    48, 93, 42, 69, 35, 32, 52, 59, 53, 40, 92, 6, 30, 51, 30, 49, 39, 193, 2, 15, 253, 241, 1,
    200, 254, 56, 1, 200, 254, 56, 1, 200, 71, 62, 69, 82, 16, 19, 45, 18, 18, 64, 25, 38, 40, 70,
    69, 27, 22, 11, 10, 36, 40, 63, 0, 0, 2, 0, 10, 255, 44, 2, 253, 2, 238, 0, 41, 0, 52, 0, 190,
    75, 176, 27, 80, 88, 64, 17, 33, 28, 2, 8, 6, 44, 34, 2, 5, 8, 2, 76, 5, 4, 2, 1, 73, 27, 64,
    17, 33, 28, 2, 8, 6, 44, 34, 2, 5, 10, 2, 76, 5, 4, 2, 1, 73, 89, 75, 176, 23, 80, 88, 64, 31,
    7, 1, 6, 10, 1, 8, 5, 6, 8, 105, 4, 2, 2, 0, 0, 5, 95, 11, 9, 2, 5, 5, 52, 77, 3, 1, 1, 1, 51,
    1, 78, 27, 75, 176, 27, 80, 88, 64, 36, 0, 7, 6, 8, 7, 89, 0, 6, 10, 1, 8, 5, 6, 8, 105, 4, 2,
    2, 0, 0, 5, 95, 11, 9, 2, 5, 5, 52, 77, 3, 1, 1, 1, 51, 1, 78, 27, 64, 37, 0, 7, 0, 8, 10, 7,
    8, 105, 0, 6, 0, 10, 5, 6, 10, 105, 4, 2, 2, 0, 0, 5, 95, 11, 9, 2, 5, 5, 52, 77, 3, 1, 1, 1,
    51, 1, 78, 89, 89, 64, 18, 52, 51, 48, 46, 41, 40, 36, 35, 35, 17, 17, 17, 17, 17, 26, 12, 9,
    31, 43, 37, 20, 6, 6, 7, 39, 62, 2, 53, 17, 35, 17, 35, 17, 35, 17, 35, 17, 35, 53, 51, 53, 52,
    54, 51, 50, 22, 23, 54, 51, 50, 22, 23, 7, 38, 35, 34, 6, 21, 21, 33, 37, 52, 55, 38, 38, 35,
    34, 6, 21, 21, 51, 2, 253, 36, 69, 62, 27, 39, 42, 21, 202, 92, 193, 92, 84, 84, 89, 85, 41,
    68, 43, 48, 93, 42, 69, 35, 32, 52, 59, 53, 40, 1, 38, 254, 126, 6, 30, 51, 30, 49, 39, 193,
    32, 73, 88, 55, 28, 67, 18, 35, 63, 55, 1, 174, 254, 56, 1, 200, 254, 56, 1, 200, 71, 62, 69,
    82, 16, 19, 45, 18, 18, 64, 25, 38, 40, 70, 69, 27, 22, 11, 10, 36, 40, 63, 0, 0, 2, 0, 10,
    255, 244, 3, 89, 2, 238, 0, 45, 0, 56, 0, 221, 75, 176, 23, 80, 88, 64, 20, 38, 33, 2, 1, 9,
    48, 6, 2, 2, 1, 45, 1, 11, 3, 3, 76, 39, 1, 9, 74, 27, 64, 20, 39, 1, 9, 10, 38, 33, 2, 1, 9,
    48, 6, 2, 2, 12, 45, 1, 11, 3, 4, 76, 89, 75, 176, 20, 80, 88, 64, 37, 10, 1, 9, 12, 1, 1, 2,
    9, 1, 105, 7, 5, 2, 3, 3, 2, 95, 13, 8, 2, 2, 2, 52, 77, 0, 11, 11, 0, 95, 6, 4, 2, 0, 0, 51,
    0, 78, 27, 75, 176, 23, 80, 88, 64, 41, 10, 1, 9, 12, 1, 1, 2, 9, 1, 105, 7, 5, 2, 3, 3, 2, 95,
    13, 8, 2, 2, 2, 52, 77, 6, 1, 4, 4, 51, 77, 0, 11, 11, 0, 97, 0, 0, 0, 56, 0, 78, 27, 64, 47,
    0, 10, 0, 1, 12, 10, 1, 105, 0, 9, 0, 12, 2, 9, 12, 105, 7, 5, 2, 3, 3, 2, 95, 13, 8, 2, 2, 2,
    52, 77, 6, 1, 4, 4, 51, 77, 0, 11, 11, 0, 97, 0, 0, 0, 56, 0, 78, 89, 89, 64, 22, 56, 55, 52,
    50, 44, 42, 36, 34, 31, 29, 17, 17, 17, 17, 17, 17, 19, 37, 33, 14, 9, 31, 43, 37, 6, 35, 34,
    38, 53, 17, 38, 38, 35, 34, 6, 21, 21, 51, 7, 35, 17, 35, 17, 35, 17, 35, 17, 35, 53, 51, 53,
    52, 54, 51, 50, 22, 23, 54, 51, 50, 22, 23, 55, 17, 20, 22, 51, 50, 55, 1, 52, 55, 38, 38, 35,
    34, 6, 21, 21, 51, 3, 89, 37, 41, 51, 54, 31, 52, 32, 49, 39, 128, 10, 118, 92, 193, 92, 84,
    84, 89, 85, 41, 68, 43, 47, 86, 34, 55, 33, 91, 15, 18, 19, 15, 254, 58, 6, 30, 51, 30, 49, 39,
    193, 6, 18, 59, 57, 2, 43, 9, 8, 36, 40, 73, 71, 254, 56, 1, 200, 254, 56, 1, 200, 71, 62, 69,
    82, 16, 19, 45, 10, 10, 12, 253, 132, 21, 21, 6, 2, 17, 25, 21, 11, 10, 36, 40, 63, 0, 0, 2, 0,
    10, 0, 0, 2, 113, 2, 238, 0, 30, 0, 41, 0, 144, 75, 176, 23, 80, 88, 64, 12, 27, 23, 2, 9, 7,
    33, 28, 2, 0, 9, 2, 76, 27, 64, 15, 27, 23, 2, 9, 7, 28, 1, 10, 9, 33, 1, 0, 10, 3, 76, 89, 75,
    176, 23, 80, 88, 64, 32, 8, 1, 7, 10, 12, 2, 9, 0, 7, 9, 105, 5, 3, 2, 1, 1, 0, 95, 11, 6, 2,
    0, 0, 52, 77, 4, 1, 2, 2, 51, 2, 78, 27, 64, 38, 0, 8, 12, 1, 9, 10, 8, 9, 105, 0, 7, 0, 10, 0,
    7, 10, 105, 5, 3, 2, 1, 1, 0, 95, 11, 6, 2, 0, 0, 52, 77, 4, 1, 2, 2, 51, 2, 78, 89, 64, 22, 0,
    0, 41, 40, 37, 35, 0, 30, 0, 29, 35, 35, 17, 17, 17, 17, 17, 17, 19, 13, 9, 31, 43, 0, 6, 21,
    21, 51, 7, 35, 17, 35, 17, 35, 17, 35, 17, 35, 53, 51, 53, 52, 54, 51, 50, 22, 23, 54, 51, 50,
    23, 7, 38, 35, 7, 52, 55, 38, 38, 35, 34, 6, 21, 21, 51, 1, 251, 36, 108, 10, 98, 92, 193, 92,
    84, 84, 89, 85, 41, 68, 42, 45, 80, 42, 39, 19, 28, 29, 170, 6, 30, 51, 30, 49, 39, 193, 2,
    164, 37, 39, 73, 71, 254, 56, 1, 200, 254, 56, 1, 200, 71, 62, 69, 82, 16, 19, 45, 11, 71, 8,
    77, 25, 21, 11, 10, 36, 40, 63, 0, 0, 1, 0, 10, 255, 44, 1, 224, 2, 238, 0, 32, 0, 54, 64, 51,
    24, 1, 5, 4, 25, 1, 3, 5, 2, 76, 5, 4, 2, 1, 73, 0, 4, 0, 5, 3, 4, 5, 105, 2, 1, 0, 0, 3, 95,
    6, 1, 3, 3, 52, 77, 0, 1, 1, 51, 1, 78, 19, 36, 35, 17, 17, 17, 26, 7, 9, 29, 43, 37, 20, 6, 6,
    7, 39, 62, 2, 53, 17, 35, 17, 35, 17, 35, 53, 51, 53, 52, 54, 51, 50, 22, 23, 7, 38, 35, 34, 6,
    21, 21, 33, 1, 224, 36, 69, 62, 27, 39, 42, 21, 202, 92, 84, 84, 90, 92, 42, 69, 35, 32, 52,
    59, 53, 40, 1, 38, 32, 73, 88, 55, 28, 67, 18, 35, 63, 55, 1, 174, 254, 56, 1, 200, 71, 69, 70,
    84, 18, 18, 64, 25, 38, 40, 70, 0, 1, 0, 10, 0, 0, 1, 224, 2, 238, 0, 24, 0, 100, 64, 10, 2, 1,
    0, 7, 3, 1, 1, 0, 2, 76, 75, 176, 25, 80, 88, 64, 30, 0, 0, 0, 7, 97, 8, 1, 7, 7, 82, 77, 5, 1,
    3, 3, 1, 95, 6, 1, 1, 1, 83, 77, 4, 1, 2, 2, 81, 2, 78, 27, 64, 28, 8, 1, 7, 0, 0, 1, 7, 0,
    105, 5, 1, 3, 3, 1, 95, 6, 1, 1, 1, 83, 77, 4, 1, 2, 2, 81, 2, 78, 89, 64, 16, 0, 0, 0, 24, 0,
    23, 17, 17, 17, 17, 17, 19, 36, 9, 11, 29, 43, 0, 22, 23, 7, 38, 35, 34, 6, 21, 21, 33, 17, 35,
    17, 35, 17, 35, 17, 35, 53, 51, 53, 52, 54, 51, 1, 62, 69, 35, 32, 52, 59, 53, 40, 1, 38, 92,
    202, 92, 84, 84, 90, 92, 2, 238, 18, 18, 64, 25, 38, 40, 70, 253, 241, 1, 200, 254, 56, 1, 200,
    71, 69, 70, 84, 0, 1, 0, 10, 255, 244, 2, 60, 2, 238, 0, 36, 0, 160, 64, 15, 30, 29, 2, 1, 7,
    6, 1, 2, 1, 36, 1, 8, 3, 3, 76, 75, 176, 20, 80, 88, 64, 34, 0, 1, 1, 7, 97, 0, 7, 7, 82, 77,
    5, 1, 3, 3, 2, 95, 6, 1, 2, 2, 83, 77, 0, 8, 8, 0, 97, 4, 1, 0, 0, 87, 0, 78, 27, 75, 176, 25,
    80, 88, 64, 38, 0, 1, 1, 7, 97, 0, 7, 7, 82, 77, 5, 1, 3, 3, 2, 95, 6, 1, 2, 2, 83, 77, 0, 4,
    4, 81, 77, 0, 8, 8, 0, 97, 0, 0, 0, 87, 0, 78, 27, 64, 36, 0, 7, 0, 1, 2, 7, 1, 105, 5, 1, 3,
    3, 2, 95, 6, 1, 2, 2, 83, 77, 0, 4, 4, 81, 77, 0, 8, 8, 0, 97, 0, 0, 0, 87, 0, 78, 89, 89, 64,
    12, 38, 35, 17, 17, 17, 17, 19, 37, 33, 9, 11, 31, 43, 37, 6, 35, 34, 38, 53, 17, 38, 38, 35,
    34, 6, 21, 21, 51, 7, 35, 17, 35, 17, 35, 53, 51, 53, 52, 54, 51, 50, 22, 23, 55, 17, 20, 22,
    51, 50, 55, 2, 60, 37, 41, 51, 54, 31, 52, 32, 49, 39, 128, 10, 118, 92, 84, 84, 89, 85, 34,
    55, 33, 91, 15, 18, 19, 15, 6, 18, 59, 57, 2, 43, 9, 8, 36, 40, 73, 71, 254, 56, 1, 200, 71,
    72, 69, 82, 10, 10, 12, 253, 132, 21, 21, 6, 0, 3, 0, 65, 0, 0, 1, 191, 2, 177, 0, 28, 0, 37,
    0, 41, 0, 193, 64, 20, 7, 1, 0, 1, 6, 1, 3, 0, 30, 1, 5, 4, 19, 16, 15, 3, 2, 5, 4, 76, 75,
    176, 28, 80, 88, 64, 39, 8, 1, 3, 0, 4, 5, 3, 4, 105, 10, 1, 7, 0, 6, 7, 6, 99, 0, 0, 0, 1, 97,
    0, 1, 1, 113, 77, 9, 1, 5, 5, 2, 97, 0, 2, 2, 109, 2, 78, 27, 75, 176, 31, 80, 88, 64, 37, 8,
    1, 3, 0, 4, 5, 3, 4, 105, 9, 1, 5, 0, 2, 7, 5, 2, 105, 10, 1, 7, 0, 6, 7, 6, 99, 0, 0, 0, 1,
    97, 0, 1, 1, 113, 0, 78, 27, 64, 44, 0, 1, 0, 0, 3, 1, 0, 105, 8, 1, 3, 0, 4, 5, 3, 4, 105, 9,
    1, 5, 0, 2, 7, 5, 2, 105, 10, 1, 7, 6, 6, 7, 87, 10, 1, 7, 7, 6, 95, 0, 6, 7, 6, 79, 89, 89,
    64, 28, 38, 38, 29, 29, 0, 0, 38, 41, 38, 41, 40, 39, 29, 37, 29, 36, 33, 31, 0, 28, 0, 27, 43,
    35, 35, 11, 13, 25, 43, 1, 53, 52, 38, 35, 34, 7, 39, 54, 51, 50, 21, 21, 20, 22, 23, 7, 38,
    38, 39, 6, 6, 35, 34, 38, 53, 52, 54, 51, 22, 55, 53, 35, 34, 21, 20, 22, 51, 19, 21, 33, 53,
    1, 57, 40, 43, 49, 64, 22, 78, 72, 157, 16, 17, 19, 35, 43, 11, 21, 65, 40, 63, 73, 99, 91, 25,
    33, 48, 106, 34, 31, 223, 254, 136, 2, 13, 24, 39, 32, 21, 62, 28, 135, 170, 23, 22, 6, 61, 4,
    27, 28, 30, 30, 67, 55, 64, 68, 188, 53, 80, 72, 29, 32, 254, 252, 77, 77, 0, 3, 0, 56, 0, 0,
    1, 188, 2, 177, 0, 11, 0, 20, 0, 24, 0, 137, 75, 176, 28, 80, 88, 64, 30, 0, 4, 0, 5, 4, 5, 99,
    7, 1, 3, 3, 1, 97, 6, 1, 1, 1, 113, 77, 0, 2, 2, 0, 97, 0, 0, 0, 109, 0, 78, 27, 75, 176, 31,
    80, 88, 64, 28, 0, 2, 0, 0, 4, 2, 0, 105, 0, 4, 0, 5, 4, 5, 99, 7, 1, 3, 3, 1, 97, 6, 1, 1, 1,
    113, 3, 78, 27, 64, 34, 6, 1, 1, 7, 1, 3, 2, 1, 3, 105, 0, 2, 0, 0, 4, 2, 0, 105, 0, 4, 5, 5,
    4, 87, 0, 4, 4, 5, 95, 0, 5, 4, 5, 79, 89, 89, 64, 22, 12, 12, 0, 0, 24, 23, 22, 21, 12, 20,
    12, 19, 16, 14, 0, 11, 0, 10, 36, 8, 13, 23, 43, 0, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51,
    6, 21, 20, 51, 50, 53, 52, 38, 35, 3, 33, 21, 33, 1, 87, 101, 103, 91, 92, 102, 104, 91, 100,
    99, 99, 49, 49, 189, 1, 120, 254, 136, 2, 177, 111, 98, 95, 114, 112, 97, 95, 114, 69, 140,
    140, 140, 72, 68, 253, 225, 77, 0, 1, 0, 92, 255, 43, 1, 254, 2, 15, 0, 27, 0, 45, 64, 42, 24,
    5, 2, 2, 1, 12, 1, 2, 0, 2, 2, 76, 17, 16, 2, 3, 0, 73, 3, 1, 1, 1, 67, 77, 0, 2, 2, 0, 97, 0,
    0, 0, 65, 0, 78, 18, 34, 24, 40, 4, 10, 26, 43, 36, 23, 7, 38, 38, 39, 53, 6, 6, 35, 34, 38,
    39, 22, 22, 21, 21, 7, 17, 51, 17, 20, 51, 50, 55, 17, 51, 17, 1, 228, 26, 86, 11, 9, 4, 24,
    71, 43, 35, 45, 16, 9, 8, 91, 92, 79, 80, 49, 92, 80, 80, 12, 26, 39, 32, 1, 42, 56, 23, 27,
    28, 60, 46, 106, 11, 2, 228, 254, 141, 89, 96, 1, 108, 254, 165, 0, 2, 0, 55, 255, 244, 1, 247,
    2, 167, 0, 11, 0, 23, 0, 76, 75, 176, 49, 80, 88, 64, 23, 5, 1, 3, 3, 1, 97, 4, 1, 1, 1, 80,
    77, 0, 2, 2, 0, 97, 0, 0, 0, 87, 0, 78, 27, 64, 21, 4, 1, 1, 5, 1, 3, 2, 1, 3, 105, 0, 2, 2, 0,
    97, 0, 0, 0, 87, 0, 78, 89, 64, 18, 12, 12, 0, 0, 12, 23, 12, 22, 18, 16, 0, 11, 0, 10, 36, 6,
    11, 23, 43, 0, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51, 6, 6, 21, 20, 22, 51, 50, 54, 53, 52,
    38, 35, 1, 134, 113, 113, 111, 111, 113, 113, 111, 65, 63, 63, 65, 64, 64, 64, 64, 2, 167, 177,
    168, 168, 178, 178, 168, 168, 177, 73, 128, 144, 144, 129, 129, 144, 143, 129, 0, 1, 0, 35, 0,
    0, 1, 67, 2, 157, 0, 6, 0, 49, 183, 4, 3, 2, 3, 0, 1, 1, 76, 75, 176, 25, 80, 88, 64, 11, 0, 1,
    1, 80, 77, 0, 0, 0, 81, 0, 78, 27, 64, 11, 0, 1, 1, 0, 95, 0, 0, 0, 81, 0, 78, 89, 180, 20, 16,
    2, 11, 24, 43, 33, 35, 17, 7, 39, 55, 51, 1, 67, 92, 156, 40, 207, 81, 2, 59, 95, 65, 128, 0,
    1, 0, 25, 0, 0, 1, 189, 2, 167, 0, 25, 0, 81, 64, 11, 22, 21, 2, 0, 2, 11, 1, 1, 0, 2, 76, 75,
    176, 49, 80, 88, 64, 22, 0, 2, 2, 3, 97, 4, 1, 3, 3, 80, 77, 0, 0, 0, 1, 95, 0, 1, 1, 81, 1,
    78, 27, 64, 20, 4, 1, 3, 0, 2, 0, 3, 2, 105, 0, 0, 0, 1, 95, 0, 1, 1, 81, 1, 78, 89, 64, 12, 0,
    0, 0, 25, 0, 24, 39, 17, 23, 5, 11, 25, 43, 0, 22, 22, 21, 20, 6, 6, 7, 33, 7, 33, 53, 62, 2,
    53, 52, 38, 35, 34, 6, 7, 39, 54, 54, 51, 1, 32, 91, 50, 55, 114, 116, 1, 45, 11, 254, 117,
    134, 112, 48, 60, 50, 41, 62, 35, 60, 41, 100, 62, 2, 167, 48, 83, 52, 61, 112, 130, 116, 77,
    73, 139, 129, 96, 55, 52, 59, 34, 39, 48, 51, 50, 0, 1, 0, 15, 255, 244, 1, 188, 2, 167, 0, 41,
    0, 104, 64, 16, 39, 38, 2, 3, 4, 6, 1, 2, 3, 17, 16, 2, 1, 2, 3, 76, 75, 176, 49, 80, 88, 64,
    30, 0, 3, 0, 2, 1, 3, 2, 105, 0, 4, 4, 5, 97, 6, 1, 5, 5, 80, 77, 0, 1, 1, 0, 97, 0, 0, 0, 87,
    0, 78, 27, 64, 28, 6, 1, 5, 0, 4, 3, 5, 4, 105, 0, 3, 0, 2, 1, 3, 2, 105, 0, 1, 1, 0, 97, 0, 0,
    0, 87, 0, 78, 89, 64, 14, 0, 0, 0, 41, 0, 40, 36, 33, 36, 37, 44, 7, 11, 27, 43, 0, 22, 22, 21,
    20, 6, 7, 22, 22, 21, 20, 6, 6, 35, 34, 38, 39, 55, 22, 22, 51, 50, 54, 53, 52, 38, 35, 35, 55,
    51, 50, 54, 53, 52, 38, 35, 34, 6, 7, 39, 54, 51, 1, 31, 89, 47, 71, 59, 67, 84, 56, 104, 68,
    61, 102, 38, 55, 33, 69, 41, 63, 72, 68, 65, 50, 11, 34, 52, 69, 60, 51, 39, 65, 34, 48, 85,
    106, 2, 167, 46, 78, 46, 61, 79, 14, 6, 84, 72, 58, 94, 53, 45, 45, 51, 34, 32, 71, 60, 66, 54,
    71, 62, 56, 47, 55, 28, 32, 55, 79, 0, 0, 1, 0, 40, 0, 0, 1, 246, 2, 167, 0, 14, 0, 44, 64, 41,
    6, 1, 0, 3, 1, 76, 8, 7, 2, 4, 74, 5, 1, 3, 2, 1, 0, 1, 3, 0, 103, 0, 4, 4, 1, 95, 0, 1, 1, 81,
    1, 78, 17, 17, 20, 17, 17, 16, 6, 11, 28, 43, 37, 35, 21, 35, 53, 33, 53, 19, 23, 3, 51, 55,
    51, 21, 51, 1, 246, 87, 89, 254, 226, 201, 77, 181, 190, 8, 80, 87, 165, 165, 165, 66, 1, 192,
    32, 254, 103, 180, 180, 0, 0, 1, 0, 26, 255, 244, 1, 200, 2, 157, 0, 30, 0, 109, 64, 11, 2, 1,
    4, 1, 15, 14, 2, 3, 5, 2, 76, 75, 176, 25, 80, 88, 64, 37, 0, 5, 4, 3, 4, 5, 3, 128, 0, 1, 0,
    4, 5, 1, 4, 105, 0, 0, 0, 6, 95, 0, 6, 6, 80, 77, 0, 3, 3, 2, 97, 0, 2, 2, 87, 2, 78, 27, 64,
    35, 0, 5, 4, 3, 4, 5, 3, 128, 0, 6, 0, 0, 1, 6, 0, 103, 0, 1, 0, 4, 5, 1, 4, 105, 0, 3, 3, 2,
    97, 0, 2, 2, 87, 2, 78, 89, 64, 10, 17, 18, 36, 37, 37, 34, 16, 7, 11, 29, 43, 1, 33, 21, 54,
    51, 50, 22, 21, 20, 6, 6, 35, 34, 38, 39, 55, 22, 22, 51, 50, 54, 53, 52, 38, 35, 34, 6, 7, 35,
    17, 33, 1, 164, 254, 251, 51, 56, 86, 104, 58, 105, 69, 61, 96, 41, 54, 32, 68, 43, 64, 73, 66,
    56, 26, 44, 25, 72, 1, 106, 2, 85, 197, 26, 113, 99, 66, 103, 57, 43, 42, 53, 32, 31, 80, 73,
    73, 66, 11, 12, 1, 81, 0, 2, 0, 55, 255, 244, 1, 237, 2, 167, 0, 24, 0, 35, 0, 111, 64, 15, 16,
    1, 2, 1, 17, 1, 3, 2, 32, 22, 2, 5, 4, 3, 76, 75, 176, 49, 80, 88, 64, 31, 6, 1, 3, 0, 4, 5, 3,
    4, 105, 0, 2, 2, 1, 97, 0, 1, 1, 80, 77, 7, 1, 5, 5, 0, 97, 0, 0, 0, 87, 0, 78, 27, 64, 29, 0,
    1, 0, 2, 3, 1, 2, 105, 6, 1, 3, 0, 4, 5, 3, 4, 105, 7, 1, 5, 5, 0, 97, 0, 0, 0, 87, 0, 78, 89,
    64, 20, 25, 25, 0, 0, 25, 35, 25, 34, 30, 28, 0, 24, 0, 23, 35, 37, 38, 8, 11, 25, 43, 0, 22,
    22, 21, 20, 6, 6, 35, 34, 38, 53, 52, 54, 54, 51, 50, 23, 7, 38, 35, 34, 6, 7, 54, 51, 18, 54,
    53, 52, 35, 34, 6, 7, 22, 22, 51, 1, 103, 84, 50, 57, 97, 59, 117, 108, 61, 114, 78, 76, 62,
    36, 47, 56, 72, 84, 4, 62, 99, 30, 62, 108, 44, 74, 26, 3, 63, 66, 1, 184, 48, 96, 69, 71, 109,
    59, 173, 153, 109, 165, 91, 41, 61, 29, 138, 116, 88, 254, 133, 88, 75, 143, 49, 43, 110, 104,
    0, 1, 0, 25, 255, 246, 1, 158, 2, 157, 0, 6, 0, 57, 64, 10, 0, 1, 0, 1, 1, 76, 2, 1, 0, 73, 75,
    176, 25, 80, 88, 64, 11, 0, 0, 0, 1, 95, 0, 1, 1, 80, 0, 78, 27, 64, 16, 0, 1, 0, 0, 1, 87, 0,
    1, 1, 0, 95, 0, 0, 1, 0, 79, 89, 180, 17, 19, 2, 11, 24, 43, 1, 3, 39, 19, 33, 53, 33, 1, 158,
    250, 84, 241, 254, 216, 1, 133, 2, 88, 253, 158, 28, 2, 64, 75, 0, 0, 3, 0, 45, 255, 244, 1,
    250, 2, 167, 0, 26, 0, 39, 0, 53, 0, 86, 64, 9, 47, 33, 26, 12, 4, 3, 2, 1, 76, 75, 176, 49,
    80, 88, 64, 23, 4, 1, 2, 2, 1, 97, 0, 1, 1, 80, 77, 5, 1, 3, 3, 0, 97, 0, 0, 0, 87, 0, 78, 27,
    64, 21, 0, 1, 4, 1, 2, 3, 1, 2, 105, 5, 1, 3, 3, 0, 97, 0, 0, 0, 87, 0, 78, 89, 64, 17, 40, 40,
    27, 27, 40, 53, 40, 52, 27, 39, 27, 38, 44, 36, 6, 11, 24, 43, 0, 21, 20, 6, 6, 35, 34, 38, 38,
    53, 52, 54, 55, 38, 38, 53, 52, 54, 54, 51, 50, 22, 22, 21, 20, 6, 7, 38, 6, 21, 20, 22, 23,
    23, 54, 54, 53, 52, 38, 35, 18, 54, 53, 52, 38, 38, 39, 39, 6, 6, 21, 20, 22, 51, 1, 250, 59,
    106, 67, 68, 104, 57, 67, 65, 53, 51, 57, 93, 53, 52, 93, 58, 56, 58, 141, 61, 59, 65, 17, 45,
    40, 59, 54, 61, 73, 28, 62, 56, 25, 50, 48, 72, 62, 1, 46, 123, 55, 87, 49, 48, 86, 55, 62, 84,
    28, 27, 77, 52, 54, 78, 40, 38, 77, 54, 50, 72, 29, 251, 54, 50, 48, 50, 21, 6, 26, 58, 42, 47,
    56, 253, 219, 64, 53, 36, 49, 37, 19, 9, 24, 73, 54, 55, 61, 0, 0, 2, 0, 45, 255, 234, 1, 219,
    2, 167, 0, 21, 0, 32, 0, 93, 64, 12, 23, 10, 2, 3, 2, 1, 76, 7, 6, 2, 0, 73, 75, 176, 49, 80,
    88, 64, 20, 5, 1, 3, 0, 0, 3, 0, 101, 0, 2, 2, 1, 97, 4, 1, 1, 1, 80, 2, 78, 27, 64, 27, 4, 1,
    1, 0, 2, 3, 1, 2, 105, 5, 1, 3, 0, 0, 3, 89, 5, 1, 3, 3, 0, 97, 0, 0, 3, 0, 81, 89, 64, 18, 22,
    22, 0, 0, 22, 32, 22, 31, 27, 25, 0, 21, 0, 20, 44, 6, 11, 23, 43, 0, 22, 21, 20, 6, 6, 7, 39,
    54, 54, 55, 6, 6, 35, 34, 38, 38, 53, 52, 54, 54, 51, 18, 55, 54, 38, 35, 34, 6, 21, 20, 22,
    51, 1, 109, 110, 74, 152, 130, 21, 134, 143, 5, 23, 78, 49, 52, 84, 49, 58, 97, 59, 69, 54, 2,
    59, 64, 59, 64, 60, 51, 2, 167, 139, 121, 137, 167, 99, 38, 69, 38, 130, 108, 36, 44, 53, 97,
    65, 68, 100, 53, 254, 148, 83, 111, 97, 78, 72, 70, 71, 0, 0, 2, 0, 46, 255, 247, 1, 98, 1,
    168, 0, 11, 0, 23, 0, 42, 64, 39, 4, 1, 1, 5, 1, 3, 2, 1, 3, 105, 0, 2, 2, 0, 97, 0, 0, 0, 56,
    0, 78, 12, 12, 0, 0, 12, 23, 12, 22, 18, 16, 0, 11, 0, 10, 36, 6, 9, 23, 43, 0, 22, 21, 20, 6,
    35, 34, 38, 53, 52, 54, 51, 6, 6, 21, 20, 22, 51, 50, 54, 53, 52, 38, 35, 1, 20, 78, 78, 76,
    76, 78, 78, 76, 38, 35, 35, 38, 38, 36, 36, 38, 1, 168, 111, 105, 105, 112, 112, 105, 105, 111,
    59, 72, 85, 86, 72, 72, 86, 86, 71, 0, 1, 0, 65, 0, 0, 1, 18, 1, 161, 0, 6, 0, 27, 64, 24, 4,
    3, 2, 3, 0, 1, 1, 76, 0, 1, 1, 0, 95, 0, 0, 0, 51, 0, 78, 20, 16, 2, 9, 24, 43, 33, 35, 17, 7,
    39, 55, 51, 1, 18, 77, 98, 34, 140, 69, 1, 82, 57, 53, 83, 0, 1, 0, 55, 0, 0, 1, 88, 1, 168, 0,
    23, 0, 46, 64, 43, 21, 20, 2, 0, 2, 10, 1, 1, 0, 2, 76, 4, 1, 3, 0, 2, 0, 3, 2, 105, 0, 0, 0,
    1, 95, 0, 1, 1, 51, 1, 78, 0, 0, 0, 23, 0, 22, 39, 17, 22, 5, 9, 25, 43, 0, 22, 21, 20, 6, 6,
    7, 51, 7, 33, 53, 62, 2, 53, 52, 38, 35, 34, 6, 7, 39, 54, 51, 1, 3, 75, 33, 74, 72, 189, 8,
    254, 243, 84, 72, 31, 36, 29, 26, 38, 21, 49, 55, 85, 1, 168, 68, 52, 34, 63, 80, 65, 62, 58,
    81, 77, 54, 28, 30, 34, 20, 24, 38, 68, 0, 1, 0, 52, 255, 247, 1, 92, 1, 168, 0, 37, 0, 67, 64,
    64, 35, 1, 4, 5, 34, 1, 3, 4, 5, 1, 2, 3, 14, 1, 1, 2, 13, 1, 0, 1, 5, 76, 6, 1, 5, 0, 4, 3, 5,
    4, 105, 0, 3, 0, 2, 1, 3, 2, 105, 0, 1, 1, 0, 97, 0, 0, 0, 56, 0, 78, 0, 0, 0, 37, 0, 36, 36,
    33, 36, 35, 42, 7, 9, 27, 43, 0, 22, 21, 20, 6, 7, 22, 22, 21, 20, 6, 35, 34, 39, 55, 22, 51,
    50, 54, 53, 52, 38, 35, 35, 55, 51, 50, 54, 53, 52, 38, 35, 34, 6, 7, 39, 54, 51, 1, 5, 73, 46,
    40, 44, 56, 85, 72, 87, 52, 45, 38, 52, 37, 43, 41, 39, 34, 9, 23, 32, 40, 36, 30, 25, 42, 21,
    40, 58, 76, 1, 168, 60, 45, 38, 50, 10, 4, 52, 46, 55, 73, 60, 42, 41, 38, 33, 36, 31, 56, 33,
    30, 26, 30, 18, 19, 44, 52, 0, 1, 0, 42, 0, 0, 1, 101, 1, 168, 0, 14, 0, 44, 64, 41, 6, 1, 0,
    3, 1, 76, 8, 7, 2, 4, 74, 5, 1, 3, 2, 1, 0, 1, 3, 0, 103, 0, 4, 4, 1, 95, 0, 1, 1, 51, 1, 78,
    17, 17, 20, 17, 17, 16, 6, 9, 28, 43, 37, 35, 21, 35, 53, 35, 53, 19, 23, 7, 51, 55, 51, 21,
    51, 1, 101, 53, 76, 186, 128, 66, 113, 106, 7, 68, 53, 96, 96, 96, 54, 1, 18, 25, 243, 105,
    105, 0, 0, 1, 0, 52, 255, 247, 1, 92, 1, 161, 0, 25, 0, 62, 64, 59, 2, 1, 4, 1, 13, 1, 3, 5,
    12, 1, 2, 3, 3, 76, 0, 5, 4, 3, 4, 5, 3, 128, 0, 6, 0, 0, 1, 6, 0, 103, 0, 1, 0, 4, 5, 1, 4,
    105, 0, 3, 3, 2, 97, 0, 2, 2, 56, 2, 78, 17, 17, 35, 35, 36, 34, 16, 7, 9, 29, 43, 1, 35, 21,
    54, 51, 50, 22, 21, 20, 6, 35, 34, 39, 55, 22, 51, 50, 54, 53, 52, 35, 34, 7, 35, 53, 51, 1,
    65, 165, 33, 34, 56, 69, 88, 72, 80, 56, 46, 37, 51, 38, 44, 72, 28, 30, 57, 250, 1, 103, 104,
    15, 72, 62, 65, 80, 58, 43, 40, 43, 41, 78, 15, 218, 0, 0, 2, 0, 49, 255, 247, 1, 95, 1, 168,
    0, 21, 0, 31, 0, 70, 64, 67, 13, 1, 2, 1, 14, 1, 3, 2, 19, 1, 4, 3, 28, 1, 5, 4, 4, 76, 0, 1,
    0, 2, 3, 1, 2, 105, 6, 1, 3, 0, 4, 5, 3, 4, 105, 7, 1, 5, 5, 0, 97, 0, 0, 0, 56, 0, 78, 22, 22,
    0, 0, 22, 31, 22, 30, 27, 25, 0, 21, 0, 20, 35, 36, 36, 8, 9, 25, 43, 0, 22, 21, 20, 6, 35, 34,
    38, 53, 52, 54, 51, 50, 23, 7, 38, 35, 34, 6, 7, 54, 51, 22, 54, 53, 52, 35, 34, 7, 22, 22, 51,
    1, 26, 69, 83, 64, 80, 75, 94, 82, 53, 41, 29, 33, 31, 43, 51, 4, 41, 60, 9, 35, 63, 47, 34, 2,
    34, 39, 1, 22, 72, 64, 66, 85, 107, 95, 105, 126, 26, 49, 18, 72, 64, 47, 229, 49, 42, 81, 45,
    67, 60, 0, 1, 0, 67, 255, 248, 1, 77, 1, 161, 0, 6, 0, 35, 64, 32, 0, 1, 0, 1, 1, 76, 2, 1, 2,
    0, 73, 0, 1, 0, 0, 1, 87, 0, 1, 1, 0, 95, 0, 0, 1, 0, 79, 17, 19, 2, 9, 24, 43, 1, 3, 39, 19,
    35, 53, 33, 1, 77, 162, 71, 153, 186, 1, 10, 1, 106, 254, 142, 24, 1, 84, 61, 0, 3, 0, 42, 255,
    247, 1, 102, 1, 168, 0, 20, 0, 33, 0, 45, 0, 50, 64, 47, 40, 27, 20, 10, 4, 3, 2, 1, 76, 0, 1,
    4, 1, 2, 3, 1, 2, 105, 5, 1, 3, 3, 0, 97, 0, 0, 0, 56, 0, 78, 34, 34, 21, 21, 34, 45, 34, 44,
    21, 33, 21, 32, 41, 35, 6, 9, 24, 43, 36, 21, 20, 6, 35, 34, 38, 53, 52, 54, 55, 38, 53, 52,
    54, 51, 50, 22, 21, 20, 7, 38, 6, 21, 20, 22, 23, 23, 54, 54, 53, 52, 38, 35, 18, 54, 53, 52,
    38, 39, 39, 6, 21, 20, 22, 51, 1, 102, 88, 71, 71, 86, 43, 41, 66, 82, 59, 59, 81, 72, 98, 35,
    33, 36, 12, 26, 22, 33, 31, 36, 42, 36, 47, 20, 54, 42, 36, 185, 73, 52, 69, 68, 52, 37, 52,
    17, 34, 64, 49, 60, 56, 50, 59, 35, 146, 29, 27, 26, 29, 11, 5, 16, 33, 23, 25, 30, 254, 191,
    35, 28, 29, 33, 15, 7, 26, 57, 30, 34, 0, 2, 0, 50, 255, 240, 1, 94, 1, 168, 0, 19, 0, 30, 0,
    63, 64, 60, 21, 1, 3, 2, 10, 1, 0, 3, 2, 76, 7, 6, 2, 0, 73, 4, 1, 1, 0, 2, 3, 1, 2, 105, 5, 1,
    3, 0, 0, 3, 89, 5, 1, 3, 3, 0, 97, 0, 0, 3, 0, 81, 20, 20, 0, 0, 20, 30, 20, 29, 25, 23, 0, 19,
    0, 18, 44, 6, 9, 23, 43, 0, 22, 21, 20, 6, 6, 7, 39, 54, 54, 55, 6, 6, 35, 34, 38, 53, 52, 54,
    51, 22, 55, 54, 38, 35, 34, 6, 21, 20, 22, 51, 1, 16, 78, 53, 107, 90, 16, 86, 90, 7, 15, 49,
    31, 52, 70, 86, 63, 40, 31, 1, 33, 38, 34, 38, 35, 30, 1, 168, 87, 74, 85, 108, 65, 21, 56, 21,
    71, 61, 20, 25, 74, 62, 64, 76, 219, 45, 63, 54, 43, 39, 41, 39, 255, 255, 0, 46, 1, 8, 1, 98,
    2, 185, 1, 7, 0, 155, 0, 0, 1, 17, 0, 9, 177, 0, 2, 184, 1, 17, 176, 53, 43, 0, 255, 255, 0,
    65, 1, 16, 1, 18, 2, 177, 1, 7, 0, 156, 0, 0, 1, 16, 0, 9, 177, 0, 1, 184, 1, 16, 176, 53, 43,
    0, 255, 255, 0, 55, 1, 16, 1, 88, 2, 184, 1, 7, 0, 157, 0, 0, 1, 16, 0, 9, 177, 0, 1, 184, 1,
    16, 176, 53, 43, 0, 255, 255, 0, 52, 1, 7, 1, 92, 2, 184, 1, 7, 0, 158, 0, 0, 1, 16, 0, 9, 177,
    0, 1, 184, 1, 16, 176, 53, 43, 0, 255, 255, 0, 42, 1, 16, 1, 101, 2, 184, 1, 7, 0, 159, 0, 0,
    1, 16, 0, 9, 177, 0, 1, 184, 1, 16, 176, 53, 43, 0, 255, 255, 0, 52, 1, 7, 1, 92, 2, 177, 1, 7,
    0, 160, 0, 0, 1, 16, 0, 9, 177, 0, 1, 184, 1, 16, 176, 53, 43, 0, 255, 255, 0, 49, 1, 7, 1, 95,
    2, 184, 1, 7, 0, 161, 0, 0, 1, 16, 0, 9, 177, 0, 2, 184, 1, 16, 176, 53, 43, 0, 255, 255, 0,
    67, 1, 8, 1, 77, 2, 177, 1, 7, 0, 162, 0, 0, 1, 16, 0, 9, 177, 0, 1, 184, 1, 16, 176, 53, 43,
    0, 255, 255, 0, 42, 1, 7, 1, 102, 2, 184, 1, 7, 0, 163, 0, 0, 1, 16, 0, 9, 177, 0, 3, 184, 1,
    16, 176, 53, 43, 0, 255, 255, 0, 50, 1, 0, 1, 94, 2, 184, 1, 7, 0, 164, 0, 0, 1, 16, 0, 9, 177,
    0, 2, 184, 1, 16, 176, 53, 43, 0, 255, 255, 0, 65, 1, 66, 1, 18, 2, 227, 1, 7, 0, 156, 0, 0, 1,
    66, 0, 9, 177, 0, 1, 184, 1, 66, 176, 53, 43, 0, 255, 255, 0, 55, 1, 66, 1, 88, 2, 234, 1, 7,
    0, 157, 0, 0, 1, 66, 0, 9, 177, 0, 1, 184, 1, 66, 176, 53, 43, 0, 255, 255, 0, 52, 1, 57, 1,
    92, 2, 234, 1, 7, 0, 158, 0, 0, 1, 66, 0, 9, 177, 0, 1, 184, 1, 66, 176, 53, 43, 0, 0, 1, 255,
    89, 255, 178, 1, 43, 2, 238, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 1, 1, 39, 1, 1, 43, 254, 106,
    60, 1, 151, 2, 209, 252, 225, 29, 3, 31, 255, 255, 0, 65, 255, 178, 3, 108, 2, 238, 0, 34, 0,
    166, 0, 0, 0, 35, 0, 178, 1, 144, 0, 0, 0, 3, 0, 157, 2, 20, 0, 0, 255, 255, 0, 65, 255, 178,
    3, 121, 2, 238, 0, 34, 0, 166, 0, 0, 0, 35, 0, 178, 1, 144, 0, 0, 0, 3, 0, 159, 2, 20, 0, 0,
    255, 255, 0, 52, 255, 178, 3, 121, 2, 238, 0, 34, 0, 168, 0, 0, 0, 35, 0, 178, 1, 144, 0, 0, 0,
    3, 0, 159, 2, 20, 0, 0, 0, 1, 0, 50, 255, 244, 0, 189, 0, 127, 0, 11, 0, 25, 64, 22, 2, 1, 1,
    1, 0, 97, 0, 0, 0, 87, 0, 78, 0, 0, 0, 11, 0, 10, 36, 3, 11, 23, 43, 54, 22, 21, 20, 6, 35, 34,
    38, 53, 52, 54, 51, 149, 40, 40, 30, 29, 40, 40, 29, 127, 40, 29, 29, 41, 41, 29, 29, 40, 0, 1,
    0, 38, 255, 90, 0, 189, 0, 127, 0, 13, 0, 37, 64, 34, 7, 1, 0, 1, 1, 76, 2, 1, 1, 0, 0, 1, 89,
    2, 1, 1, 1, 0, 95, 0, 0, 1, 0, 79, 0, 0, 0, 13, 0, 12, 21, 3, 11, 23, 43, 54, 22, 21, 20, 7, 7,
    35, 55, 38, 38, 53, 52, 54, 51, 149, 40, 18, 67, 66, 40, 13, 15, 40, 29, 127, 40, 29, 31, 40,
    153, 166, 10, 30, 18, 29, 40, 0, 255, 255, 0, 50, 255, 244, 0, 189, 1, 239, 0, 34, 0, 182, 0,
    0, 1, 7, 0, 182, 0, 0, 1, 112, 0, 9, 177, 1, 1, 184, 1, 112, 176, 53, 43, 0, 255, 255, 0, 38,
    255, 90, 0, 189, 1, 239, 0, 34, 0, 183, 0, 0, 1, 7, 0, 182, 0, 0, 1, 112, 0, 9, 177, 1, 1, 184,
    1, 112, 176, 53, 43, 0, 255, 255, 0, 50, 255, 244, 2, 175, 0, 127, 0, 35, 0, 182, 0, 249, 0, 0,
    0, 35, 0, 182, 1, 242, 0, 0, 0, 2, 0, 182, 0, 0, 0, 2, 0, 51, 255, 244, 0, 190, 2, 177, 0, 3,
    0, 15, 0, 37, 64, 34, 0, 0, 0, 1, 95, 0, 1, 1, 80, 77, 4, 1, 3, 3, 2, 97, 0, 2, 2, 87, 2, 78,
    4, 4, 4, 15, 4, 14, 37, 17, 16, 5, 11, 25, 43, 55, 35, 3, 51, 2, 22, 21, 20, 6, 35, 34, 38, 53,
    52, 54, 51, 160, 81, 11, 102, 20, 40, 40, 30, 29, 40, 40, 29, 230, 1, 203, 253, 206, 40, 29,
    29, 41, 41, 29, 29, 40, 0, 2, 0, 51, 255, 54, 0, 190, 1, 239, 0, 11, 0, 15, 0, 73, 75, 176, 46,
    80, 88, 64, 20, 4, 1, 1, 0, 0, 3, 1, 0, 105, 0, 3, 3, 2, 95, 0, 2, 2, 85, 2, 78, 27, 64, 25, 4,
    1, 1, 0, 0, 3, 1, 0, 105, 0, 3, 2, 2, 3, 87, 0, 3, 3, 2, 95, 0, 2, 3, 2, 79, 89, 64, 14, 0, 0,
    15, 14, 13, 12, 0, 11, 0, 10, 36, 5, 11, 23, 43, 18, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51,
    19, 35, 19, 51, 150, 40, 40, 29, 30, 40, 40, 30, 52, 102, 10, 81, 1, 239, 41, 29, 29, 40, 40,
    29, 29, 41, 253, 71, 1, 193, 0, 0, 2, 0, 30, 255, 244, 1, 173, 2, 189, 0, 28, 0, 40, 0, 60, 64,
    57, 26, 25, 2, 0, 1, 1, 76, 0, 0, 1, 4, 1, 0, 4, 128, 0, 1, 1, 2, 97, 5, 1, 2, 2, 86, 77, 6, 1,
    4, 4, 3, 97, 0, 3, 3, 87, 3, 78, 29, 29, 0, 0, 29, 40, 29, 39, 35, 33, 0, 28, 0, 27, 42, 27, 7,
    11, 24, 43, 0, 22, 22, 21, 20, 6, 6, 7, 6, 6, 21, 21, 35, 53, 52, 54, 54, 55, 54, 54, 53, 52,
    38, 35, 34, 7, 39, 54, 51, 2, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51, 1, 42, 87, 44, 27, 38,
    32, 42, 42, 91, 29, 40, 33, 38, 36, 54, 47, 80, 59, 63, 84, 124, 3, 40, 40, 30, 29, 40, 40, 29,
    2, 189, 43, 72, 41, 39, 55, 34, 23, 29, 49, 41, 45, 50, 43, 60, 36, 23, 25, 40, 32, 41, 45, 72,
    49, 99, 253, 194, 40, 29, 29, 41, 41, 29, 29, 40, 0, 0, 2, 0, 30, 255, 41, 1, 173, 1, 239, 0,
    11, 0, 40, 0, 59, 64, 56, 38, 37, 2, 3, 2, 1, 76, 0, 2, 1, 3, 1, 2, 3, 128, 0, 0, 5, 1, 1, 2,
    0, 1, 105, 0, 3, 3, 4, 98, 6, 1, 4, 4, 85, 4, 78, 12, 12, 0, 0, 12, 40, 12, 39, 36, 34, 24, 23,
    0, 11, 0, 10, 36, 7, 11, 23, 43, 18, 38, 53, 52, 54, 51, 50, 22, 21, 20, 6, 35, 2, 38, 38, 53,
    52, 54, 54, 55, 54, 54, 53, 53, 51, 21, 20, 6, 6, 7, 6, 6, 21, 20, 22, 51, 50, 55, 23, 6, 35,
    224, 40, 40, 30, 29, 40, 40, 29, 93, 87, 44, 27, 40, 32, 41, 41, 91, 28, 40, 33, 38, 37, 54,
    47, 80, 59, 63, 84, 124, 1, 100, 40, 29, 29, 41, 41, 29, 29, 40, 253, 197, 43, 72, 41, 40, 55,
    34, 22, 28, 47, 39, 41, 46, 42, 58, 35, 22, 24, 41, 32, 41, 45, 72, 49, 99, 0, 255, 255, 0, 50,
    0, 241, 0, 189, 1, 124, 1, 7, 0, 182, 0, 0, 0, 253, 0, 8, 177, 0, 1, 176, 253, 176, 53, 43, 0,
    1, 0, 20, 1, 103, 1, 163, 2, 227, 0, 14, 0, 42, 64, 15, 14, 13, 12, 9, 8, 7, 6, 5, 4, 3, 2, 1,
    12, 0, 73, 75, 176, 25, 80, 88, 181, 0, 0, 0, 82, 0, 78, 27, 179, 0, 0, 0, 118, 89, 179, 26, 1,
    11, 23, 43, 1, 23, 7, 39, 7, 39, 55, 39, 55, 23, 39, 51, 7, 55, 23, 1, 10, 104, 72, 79, 78, 72,
    103, 152, 27, 142, 15, 90, 15, 142, 28, 2, 16, 116, 53, 134, 134, 52, 117, 33, 82, 61, 157,
    158, 63, 83, 0, 2, 0, 15, 0, 0, 1, 247, 2, 157, 0, 27, 0, 31, 0, 171, 75, 176, 25, 80, 88, 64,
    40, 15, 6, 2, 0, 5, 3, 2, 1, 2, 0, 1, 103, 11, 1, 9, 9, 80, 77, 14, 16, 13, 3, 7, 7, 8, 95, 12,
    10, 2, 8, 8, 83, 77, 4, 1, 2, 2, 81, 2, 78, 27, 75, 176, 49, 80, 88, 64, 40, 11, 1, 9, 8, 9,
    133, 15, 6, 2, 0, 5, 3, 2, 1, 2, 0, 1, 103, 14, 16, 13, 3, 7, 7, 8, 95, 12, 10, 2, 8, 8, 83,
    77, 4, 1, 2, 2, 81, 2, 78, 27, 64, 38, 11, 1, 9, 8, 9, 133, 12, 10, 2, 8, 14, 16, 13, 3, 7, 0,
    8, 7, 104, 15, 6, 2, 0, 5, 3, 2, 1, 2, 0, 1, 103, 4, 1, 2, 2, 81, 2, 78, 89, 89, 64, 30, 0, 0,
    31, 30, 29, 28, 0, 27, 0, 27, 26, 25, 24, 23, 22, 21, 20, 19, 17, 17, 17, 17, 17, 17, 17, 17,
    17, 17, 11, 31, 43, 1, 7, 51, 21, 35, 7, 35, 55, 35, 7, 35, 55, 35, 53, 51, 55, 35, 53, 51, 55,
    51, 7, 51, 55, 51, 7, 51, 21, 35, 35, 7, 51, 1, 171, 28, 67, 77, 21, 78, 21, 154, 21, 78, 21,
    64, 74, 28, 65, 74, 20, 78, 20, 154, 20, 78, 20, 67, 154, 154, 28, 154, 1, 191, 215, 69, 163,
    163, 163, 163, 69, 215, 70, 152, 152, 152, 152, 70, 215, 0, 0, 1, 0, 105, 255, 152, 1, 159, 3,
    39, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 1, 3, 39, 19, 1, 159, 231, 79, 232, 3, 21, 252, 131, 19,
    3, 124, 0, 1, 0, 105, 255, 152, 1, 159, 3, 39, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 5, 7, 3, 55,
    1, 159, 79, 231, 78, 85, 19, 3, 125, 18, 0, 1, 0, 40, 255, 111, 1, 28, 3, 77, 0, 17, 0, 6, 179,
    17, 9, 1, 50, 43, 1, 14, 2, 21, 20, 22, 22, 23, 7, 46, 2, 53, 52, 54, 54, 55, 1, 28, 52, 61,
    35, 35, 61, 52, 58, 66, 71, 49, 49, 71, 66, 3, 37, 77, 121, 154, 103, 102, 154, 123, 76, 40,
    94, 121, 169, 111, 111, 169, 121, 94, 0, 1, 0, 40, 255, 111, 1, 28, 3, 77, 0, 17, 0, 6, 179,
    17, 7, 1, 50, 43, 18, 22, 22, 21, 20, 6, 6, 7, 39, 62, 2, 53, 52, 38, 38, 39, 55, 164, 71, 49,
    49, 71, 66, 58, 52, 61, 35, 35, 61, 52, 58, 2, 239, 121, 169, 111, 111, 169, 121, 94, 40, 76,
    123, 154, 102, 103, 154, 121, 77, 40, 0, 1, 0, 25, 255, 120, 1, 21, 3, 68, 0, 30, 0, 50, 64,
    47, 7, 1, 3, 4, 1, 76, 0, 5, 0, 0, 4, 5, 0, 105, 0, 4, 0, 3, 1, 4, 3, 105, 0, 1, 2, 2, 1, 89,
    0, 1, 1, 2, 97, 0, 2, 1, 2, 81, 21, 17, 21, 17, 28, 16, 6, 11, 28, 43, 1, 34, 6, 21, 21, 20, 6,
    7, 22, 22, 21, 21, 20, 22, 51, 21, 34, 38, 53, 53, 52, 38, 35, 53, 50, 54, 53, 53, 52, 54, 51,
    1, 21, 51, 44, 36, 39, 40, 35, 44, 51, 100, 82, 31, 39, 39, 31, 82, 100, 2, 253, 31, 37, 239,
    51, 45, 13, 14, 42, 51, 239, 37, 31, 71, 69, 80, 222, 42, 34, 76, 36, 42, 222, 80, 69, 0, 0, 1,
    0, 45, 255, 120, 1, 41, 3, 68, 0, 30, 0, 56, 64, 53, 22, 1, 1, 0, 1, 76, 6, 1, 5, 0, 4, 0, 5,
    4, 105, 0, 0, 0, 1, 3, 0, 1, 105, 0, 3, 2, 2, 3, 89, 0, 3, 3, 2, 97, 0, 2, 3, 2, 81, 0, 0, 0,
    30, 0, 30, 28, 17, 21, 17, 21, 7, 11, 27, 43, 18, 22, 21, 21, 20, 22, 51, 21, 34, 6, 21, 21,
    20, 6, 35, 53, 50, 54, 53, 53, 52, 54, 55, 38, 38, 53, 53, 52, 38, 35, 53, 145, 82, 31, 39, 39,
    31, 82, 100, 51, 44, 35, 40, 39, 36, 44, 51, 3, 68, 69, 80, 222, 42, 36, 76, 34, 42, 222, 80,
    69, 71, 31, 37, 239, 51, 42, 14, 13, 45, 51, 239, 37, 31, 71, 0, 1, 0, 65, 255, 140, 1, 16, 3,
    48, 0, 7, 0, 34, 64, 31, 0, 3, 0, 0, 1, 3, 0, 103, 0, 1, 2, 2, 1, 87, 0, 1, 1, 2, 95, 0, 2, 1,
    2, 79, 17, 17, 17, 16, 4, 11, 26, 43, 1, 35, 17, 51, 21, 35, 17, 51, 1, 16, 120, 120, 207, 207,
    2, 227, 252, 245, 76, 3, 164, 0, 0, 1, 0, 50, 255, 140, 1, 1, 3, 48, 0, 7, 0, 34, 64, 31, 0, 3,
    0, 2, 1, 3, 2, 103, 0, 1, 0, 0, 1, 87, 0, 1, 1, 0, 95, 0, 0, 1, 0, 79, 17, 17, 17, 16, 4, 11,
    26, 43, 5, 35, 53, 51, 17, 35, 53, 51, 1, 1, 207, 120, 120, 207, 116, 76, 3, 11, 77, 0, 0, 1,
    0, 60, 1, 18, 1, 87, 1, 96, 0, 3, 0, 24, 64, 21, 0, 0, 1, 1, 0, 87, 0, 0, 0, 1, 95, 0, 1, 0, 1,
    79, 17, 16, 2, 11, 24, 43, 19, 33, 21, 33, 60, 1, 27, 254, 229, 1, 96, 78, 255, 255, 0, 60, 1,
    18, 1, 87, 1, 96, 0, 2, 0, 202, 0, 0, 0, 1, 0, 17, 255, 114, 1, 247, 255, 193, 0, 3, 0, 32,
    177, 6, 100, 68, 64, 21, 0, 0, 1, 1, 0, 87, 0, 0, 0, 1, 95, 0, 1, 0, 1, 79, 17, 16, 2, 11, 24,
    43, 177, 6, 0, 68, 23, 33, 21, 33, 17, 1, 230, 254, 26, 63, 79, 0, 255, 255, 0, 55, 0, 39, 2,
    8, 2, 23, 0, 34, 0, 207, 0, 0, 0, 3, 0, 207, 0, 235, 0, 0, 255, 255, 0, 55, 0, 39, 1, 255, 2,
    23, 0, 34, 0, 208, 0, 0, 0, 3, 0, 208, 0, 226, 0, 0, 0, 1, 0, 55, 0, 39, 1, 29, 2, 23, 0, 6, 0,
    6, 179, 6, 3, 1, 50, 43, 1, 7, 23, 7, 39, 53, 55, 1, 29, 135, 135, 55, 175, 175, 1, 241, 210,
    210, 38, 216, 63, 217, 0, 1, 0, 55, 0, 39, 1, 29, 2, 23, 0, 6, 0, 6, 179, 6, 2, 1, 50, 43, 1,
    21, 7, 39, 55, 39, 55, 1, 29, 175, 55, 135, 135, 55, 1, 62, 63, 216, 38, 210, 210, 38, 255,
    255, 0, 60, 1, 171, 1, 83, 2, 177, 0, 34, 0, 210, 0, 0, 0, 3, 0, 210, 0, 180, 0, 0, 0, 1, 0,
    60, 1, 171, 0, 159, 2, 177, 0, 3, 0, 19, 64, 16, 0, 1, 1, 0, 95, 0, 0, 0, 80, 1, 78, 17, 16, 2,
    11, 24, 43, 19, 51, 3, 35, 60, 99, 15, 69, 2, 177, 254, 250, 0, 0, 1, 0, 115, 255, 129, 1, 24,
    2, 3, 0, 15, 0, 6, 179, 15, 7, 1, 50, 43, 1, 6, 6, 21, 20, 22, 23, 7, 46, 2, 53, 52, 54, 54,
    55, 1, 24, 46, 43, 43, 46, 49, 39, 47, 30, 30, 47, 39, 1, 226, 70, 126, 92, 92, 126, 70, 33,
    57, 84, 110, 70, 70, 110, 84, 57, 0, 255, 255, 0, 115, 0, 150, 1, 24, 3, 24, 1, 7, 0, 211, 0,
    0, 1, 21, 0, 9, 177, 0, 1, 184, 1, 21, 176, 53, 43, 0, 0, 1, 0, 115, 255, 129, 1, 24, 2, 3, 0,
    15, 0, 6, 179, 15, 7, 1, 50, 43, 18, 22, 22, 21, 20, 6, 6, 7, 39, 54, 54, 53, 52, 38, 39, 55,
    203, 47, 30, 30, 47, 39, 49, 46, 43, 43, 46, 49, 1, 202, 84, 110, 70, 70, 110, 84, 57, 33, 70,
    126, 92, 92, 126, 70, 33, 0, 255, 255, 0, 115, 0, 150, 1, 24, 3, 24, 1, 7, 0, 213, 0, 0, 1, 21,
    0, 9, 177, 0, 1, 184, 1, 21, 176, 53, 43, 0, 0, 1, 0, 57, 255, 102, 1, 192, 2, 172, 0, 29, 0,
    46, 64, 43, 16, 14, 11, 3, 2, 1, 29, 17, 2, 3, 2, 5, 2, 2, 0, 3, 3, 76, 0, 3, 0, 0, 3, 0, 99,
    0, 2, 2, 1, 95, 0, 1, 1, 80, 2, 78, 36, 38, 24, 19, 4, 11, 26, 43, 37, 6, 7, 21, 35, 53, 38,
    38, 53, 52, 54, 55, 53, 51, 21, 22, 23, 7, 38, 38, 35, 34, 6, 21, 20, 22, 51, 50, 54, 55, 1,
    192, 56, 63, 80, 90, 102, 103, 90, 79, 65, 54, 44, 28, 53, 32, 64, 71, 70, 65, 31, 52, 32, 46,
    45, 10, 145, 145, 12, 141, 115, 115, 149, 13, 148, 148, 9, 45, 58, 20, 19, 102, 100, 100, 95,
    19, 21, 0, 0, 2, 0, 29, 0, 88, 2, 19, 2, 83, 0, 27, 0, 39, 0, 106, 64, 33, 24, 22, 18, 16, 4,
    2, 1, 25, 15, 11, 1, 4, 3, 2, 10, 8, 4, 2, 4, 0, 3, 3, 76, 23, 17, 2, 1, 74, 9, 3, 2, 0, 73,
    75, 176, 49, 80, 88, 64, 19, 4, 1, 3, 0, 0, 3, 0, 101, 0, 2, 2, 1, 97, 0, 1, 1, 89, 2, 78, 27,
    64, 26, 0, 1, 0, 2, 3, 1, 2, 105, 4, 1, 3, 0, 0, 3, 89, 4, 1, 3, 3, 0, 97, 0, 0, 3, 0, 81, 89,
    64, 12, 28, 28, 28, 39, 28, 38, 43, 44, 37, 5, 11, 25, 43, 0, 7, 23, 7, 39, 6, 35, 34, 39, 7,
    39, 55, 38, 53, 52, 55, 39, 55, 23, 54, 51, 50, 23, 55, 23, 7, 22, 21, 6, 54, 53, 52, 38, 35,
    34, 6, 21, 20, 22, 51, 1, 236, 37, 76, 55, 78, 53, 67, 66, 52, 78, 53, 78, 36, 35, 77, 55, 78,
    49, 67, 69, 52, 79, 53, 76, 37, 151, 63, 63, 60, 59, 63, 63, 59, 1, 16, 54, 75, 55, 76, 32, 35,
    79, 55, 78, 53, 67, 65, 54, 80, 55, 80, 34, 33, 79, 55, 77, 52, 70, 136, 72, 65, 65, 72, 73,
    64, 65, 72, 0, 1, 0, 25, 255, 101, 1, 235, 3, 56, 0, 44, 0, 54, 64, 51, 26, 23, 2, 4, 3, 30,
    29, 8, 7, 4, 2, 4, 2, 76, 2, 1, 1, 1, 75, 0, 0, 1, 0, 134, 0, 3, 0, 4, 2, 3, 4, 105, 0, 2, 2,
    1, 97, 0, 1, 1, 87, 1, 78, 39, 29, 35, 17, 19, 5, 11, 27, 43, 36, 6, 7, 21, 35, 53, 38, 39, 55,
    22, 51, 50, 54, 53, 52, 38, 38, 39, 38, 38, 53, 52, 54, 55, 53, 51, 21, 22, 22, 23, 7, 38, 38,
    35, 34, 6, 21, 20, 22, 22, 23, 30, 2, 21, 1, 235, 96, 85, 80, 123, 82, 54, 72, 100, 63, 81, 25,
    62, 58, 103, 95, 98, 80, 80, 48, 77, 35, 53, 34, 73, 43, 53, 67, 24, 62, 60, 63, 84, 51, 110,
    104, 14, 147, 144, 6, 80, 59, 70, 62, 57, 33, 44, 34, 18, 32, 87, 74, 70, 94, 9, 146, 147, 5,
    37, 33, 58, 32, 28, 49, 46, 29, 39, 33, 19, 19, 46, 78, 60, 0, 1, 0, 40, 0, 0, 1, 234, 2, 167,
    0, 33, 0, 98, 64, 11, 22, 21, 2, 3, 5, 6, 1, 1, 0, 2, 76, 75, 176, 49, 80, 88, 64, 31, 6, 1, 3,
    7, 1, 2, 0, 3, 2, 103, 0, 5, 5, 4, 97, 0, 4, 4, 80, 77, 0, 0, 0, 1, 95, 0, 1, 1, 81, 1, 78, 27,
    64, 29, 0, 4, 0, 5, 3, 4, 5, 105, 6, 1, 3, 7, 1, 2, 0, 3, 2, 103, 0, 0, 0, 1, 95, 0, 1, 1, 81,
    1, 78, 89, 64, 11, 17, 19, 37, 35, 17, 22, 17, 18, 8, 11, 30, 43, 54, 6, 7, 33, 7, 33, 53, 62,
    2, 53, 53, 35, 53, 51, 53, 52, 54, 51, 50, 22, 23, 7, 38, 38, 35, 34, 6, 21, 21, 51, 21, 35,
    21, 213, 26, 35, 1, 64, 11, 254, 91, 35, 34, 13, 66, 66, 100, 89, 55, 88, 36, 60, 24, 54, 37,
    49, 53, 208, 208, 153, 56, 20, 77, 73, 13, 29, 47, 43, 117, 60, 111, 83, 103, 41, 42, 46, 28,
    26, 57, 53, 112, 60, 118, 0, 0, 1, 0, 5, 0, 0, 2, 19, 2, 157, 0, 22, 0, 101, 181, 20, 1, 0, 9,
    1, 76, 75, 176, 25, 80, 88, 64, 32, 8, 1, 0, 7, 1, 1, 2, 0, 1, 104, 6, 1, 2, 5, 1, 3, 4, 2, 3,
    103, 10, 1, 9, 9, 80, 77, 0, 4, 4, 81, 4, 78, 27, 64, 32, 10, 1, 9, 0, 9, 133, 8, 1, 0, 7, 1,
    1, 2, 0, 1, 104, 6, 1, 2, 5, 1, 3, 4, 2, 3, 103, 0, 4, 4, 81, 4, 78, 89, 64, 16, 22, 21, 19,
    18, 17, 17, 17, 17, 17, 17, 17, 17, 16, 11, 11, 31, 43, 1, 51, 21, 35, 21, 51, 21, 35, 21, 35,
    53, 35, 53, 51, 53, 35, 53, 51, 3, 51, 19, 19, 51, 1, 84, 113, 138, 138, 138, 94, 139, 139,
    139, 114, 191, 102, 164, 163, 97, 1, 90, 62, 90, 61, 133, 133, 61, 90, 62, 1, 67, 254, 217, 1,
    39, 0, 1, 0, 62, 0, 144, 1, 181, 2, 7, 0, 11, 0, 33, 64, 30, 4, 1, 0, 3, 1, 1, 2, 0, 1, 103, 0,
    2, 2, 5, 95, 0, 5, 5, 83, 2, 78, 17, 17, 17, 17, 17, 16, 6, 11, 28, 43, 1, 51, 21, 35, 21, 35,
    53, 35, 53, 51, 53, 51, 1, 35, 146, 146, 84, 145, 145, 84, 1, 113, 76, 149, 149, 76, 150, 0, 1,
    0, 62, 1, 38, 1, 182, 1, 115, 0, 3, 0, 24, 64, 21, 0, 0, 1, 1, 0, 87, 0, 0, 0, 1, 95, 0, 1, 0,
    1, 79, 17, 16, 2, 9, 24, 43, 19, 33, 21, 33, 62, 1, 120, 254, 136, 1, 115, 77, 0, 1, 0, 72, 0,
    129, 1, 172, 1, 230, 0, 11, 0, 6, 179, 9, 3, 1, 50, 43, 1, 7, 23, 7, 39, 7, 39, 55, 39, 55, 23,
    55, 1, 172, 120, 120, 56, 120, 124, 56, 120, 120, 56, 120, 124, 1, 173, 120, 124, 56, 124, 124,
    56, 120, 124, 57, 125, 125, 255, 255, 0, 62, 0, 35, 1, 182, 2, 119, 0, 39, 0, 182, 0, 131, 0,
    47, 0, 39, 0, 182, 0, 131, 1, 248, 1, 2, 0, 222, 0, 0, 0, 17, 177, 0, 1, 176, 47, 176, 53, 43,
    177, 1, 1, 184, 1, 248, 176, 53, 43, 0, 255, 255, 0, 62, 0, 196, 1, 182, 1, 210, 0, 38, 0, 222,
    0, 95, 1, 6, 0, 222, 0, 158, 0, 17, 177, 0, 1, 176, 95, 176, 53, 43, 177, 1, 1, 184, 255, 158,
    176, 53, 43, 0, 0, 1, 0, 50, 0, 115, 1, 194, 2, 39, 0, 6, 0, 6, 179, 6, 2, 1, 50, 43, 1, 21, 5,
    39, 37, 37, 55, 1, 194, 254, 145, 33, 1, 71, 254, 185, 33, 1, 124, 94, 171, 74, 144, 142, 76,
    0, 0, 1, 0, 50, 0, 115, 1, 194, 2, 39, 0, 6, 0, 6, 179, 6, 3, 1, 50, 43, 1, 5, 5, 7, 37, 53,
    37, 1, 194, 254, 185, 1, 71, 33, 254, 145, 1, 111, 1, 219, 142, 144, 74, 171, 94, 171, 255,
    255, 0, 62, 0, 0, 1, 182, 2, 30, 0, 39, 0, 222, 0, 0, 254, 218, 1, 6, 0, 221, 1, 23, 0, 17,
    177, 0, 1, 184, 254, 218, 176, 53, 43, 177, 1, 1, 176, 23, 176, 53, 43, 0, 0, 1, 0, 35, 0, 250,
    1, 197, 1, 128, 0, 22, 0, 60, 177, 6, 100, 68, 64, 49, 20, 19, 2, 2, 1, 8, 7, 2, 3, 0, 2, 76,
    0, 2, 0, 3, 2, 89, 0, 1, 0, 0, 3, 1, 0, 105, 0, 2, 2, 3, 97, 4, 1, 3, 2, 3, 81, 0, 0, 0, 22, 0,
    21, 36, 35, 36, 5, 11, 25, 43, 177, 6, 0, 68, 36, 38, 39, 38, 38, 35, 34, 7, 39, 54, 51, 50,
    22, 23, 22, 22, 51, 50, 54, 55, 23, 6, 35, 1, 34, 43, 30, 18, 24, 12, 39, 33, 56, 50, 87, 28,
    42, 28, 20, 25, 13, 21, 36, 13, 55, 47, 87, 250, 19, 19, 12, 12, 54, 29, 97, 18, 18, 13, 12,
    27, 21, 30, 91, 0, 0, 1, 0, 62, 0, 141, 1, 182, 1, 105, 0, 5, 0, 30, 64, 27, 0, 0, 1, 0, 134,
    0, 2, 1, 1, 2, 87, 0, 2, 2, 1, 95, 0, 1, 2, 1, 79, 17, 17, 16, 3, 11, 25, 43, 37, 35, 53, 33,
    53, 33, 1, 182, 83, 254, 219, 1, 120, 141, 143, 77, 0, 1, 0, 40, 2, 15, 1, 244, 3, 72, 0, 6, 0,
    33, 177, 6, 100, 68, 64, 22, 2, 1, 0, 2, 1, 76, 0, 2, 0, 2, 133, 1, 1, 0, 0, 118, 17, 18, 16,
    3, 11, 25, 43, 177, 6, 0, 68, 1, 35, 39, 7, 35, 19, 51, 1, 244, 98, 133, 132, 97, 189, 82, 2,
    15, 233, 233, 1, 57, 255, 255, 0, 92, 255, 43, 1, 254, 2, 15, 0, 2, 0, 144, 0, 0, 0, 5, 0, 45,
    255, 225, 3, 13, 2, 199, 0, 3, 0, 15, 0, 26, 0, 38, 0, 49, 0, 144, 64, 14, 2, 1, 4, 6, 1, 76,
    3, 1, 1, 74, 1, 1, 4, 73, 75, 176, 49, 80, 88, 64, 41, 0, 2, 0, 0, 5, 2, 0, 105, 10, 1, 5, 11,
    1, 7, 6, 5, 7, 105, 9, 1, 3, 3, 1, 97, 8, 1, 1, 1, 80, 77, 0, 6, 6, 4, 97, 0, 4, 4, 87, 4, 78,
    27, 64, 39, 8, 1, 1, 9, 1, 3, 2, 1, 3, 105, 0, 2, 0, 0, 5, 2, 0, 105, 10, 1, 5, 11, 1, 7, 6, 5,
    7, 105, 0, 6, 6, 4, 97, 0, 4, 4, 87, 4, 78, 89, 64, 34, 39, 39, 27, 27, 16, 16, 4, 4, 39, 49,
    39, 48, 45, 43, 27, 38, 27, 37, 33, 31, 16, 26, 16, 25, 22, 20, 4, 15, 4, 14, 40, 12, 11, 23,
    43, 1, 1, 39, 1, 4, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51, 6, 6, 21, 20, 22, 51, 50, 53,
    52, 38, 35, 0, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51, 6, 6, 21, 20, 22, 51, 50, 53, 52, 38,
    35, 2, 165, 254, 49, 64, 1, 207, 254, 178, 91, 91, 72, 71, 91, 91, 71, 44, 37, 37, 44, 81, 36,
    45, 1, 228, 90, 90, 72, 72, 91, 91, 72, 44, 37, 37, 44, 81, 36, 45, 2, 157, 253, 68, 42, 2,
    188, 32, 92, 77, 77, 92, 92, 77, 77, 92, 62, 60, 47, 46, 61, 107, 46, 61, 254, 221, 92, 77, 77,
    92, 92, 77, 77, 92, 63, 59, 47, 46, 61, 107, 46, 60, 0, 0, 2, 0, 70, 255, 43, 3, 182, 2, 189,
    0, 53, 0, 63, 0, 90, 64, 87, 21, 1, 8, 2, 56, 55, 9, 3, 3, 8, 41, 1, 5, 0, 42, 1, 6, 5, 4, 76,
    0, 2, 0, 8, 3, 2, 8, 105, 0, 4, 4, 7, 97, 10, 1, 7, 7, 86, 77, 11, 9, 2, 3, 3, 0, 97, 1, 1, 0,
    0, 81, 77, 0, 5, 5, 6, 97, 0, 6, 6, 85, 6, 78, 54, 54, 0, 0, 54, 63, 54, 62, 59, 57, 0, 53, 0,
    52, 36, 38, 36, 37, 36, 36, 37, 12, 11, 29, 43, 0, 22, 22, 21, 20, 6, 35, 34, 38, 39, 6, 6, 35,
    34, 38, 53, 52, 54, 51, 50, 22, 23, 17, 20, 22, 51, 50, 53, 52, 38, 38, 35, 34, 6, 6, 21, 20,
    22, 22, 51, 50, 55, 23, 6, 6, 35, 34, 38, 38, 53, 52, 54, 54, 51, 18, 55, 53, 38, 35, 34, 21,
    20, 22, 51, 2, 148, 192, 98, 100, 97, 56, 63, 9, 19, 71, 54, 80, 93, 120, 98, 42, 74, 41, 34,
    34, 106, 76, 148, 107, 110, 165, 88, 85, 164, 114, 95, 97, 25, 56, 99, 63, 134, 206, 115, 115,
    208, 133, 41, 33, 33, 38, 131, 48, 46, 2, 189, 107, 180, 107, 130, 168, 62, 41, 44, 57, 120,
    100, 126, 135, 18, 22, 254, 253, 62, 51, 225, 97, 144, 79, 99, 175, 111, 111, 171, 95, 34, 71,
    20, 19, 111, 206, 136, 130, 210, 121, 253, 145, 86, 247, 15, 195, 75, 78, 0, 0, 3, 0, 81, 255,
    244, 2, 177, 2, 189, 0, 31, 0, 43, 0, 53, 0, 68, 64, 65, 53, 52, 37, 25, 15, 12, 10, 9, 7, 6,
    10, 3, 2, 13, 1, 0, 3, 2, 76, 14, 1, 0, 73, 5, 1, 2, 2, 1, 97, 4, 1, 1, 1, 86, 77, 0, 3, 3, 0,
    97, 0, 0, 0, 87, 0, 78, 32, 32, 0, 0, 50, 48, 32, 43, 32, 42, 0, 31, 0, 30, 19, 17, 6, 11, 22,
    43, 0, 22, 22, 21, 20, 6, 7, 23, 54, 55, 23, 6, 7, 23, 7, 39, 6, 6, 35, 34, 38, 38, 53, 52, 54,
    55, 38, 38, 53, 52, 54, 51, 6, 6, 21, 20, 22, 23, 54, 54, 53, 52, 38, 35, 2, 6, 21, 20, 22, 51,
    50, 54, 55, 39, 1, 100, 83, 46, 75, 66, 176, 40, 20, 86, 35, 54, 112, 66, 97, 43, 108, 70, 66,
    101, 57, 70, 69, 50, 47, 95, 84, 41, 48, 38, 41, 51, 52, 50, 42, 80, 48, 77, 63, 47, 76, 35,
    200, 2, 189, 39, 70, 43, 59, 85, 39, 166, 81, 88, 25, 116, 81, 105, 54, 94, 47, 47, 46, 85, 56,
    62, 93, 44, 48, 76, 48, 68, 87, 68, 48, 38, 36, 57, 39, 31, 61, 37, 42, 47, 254, 170, 69, 44,
    55, 62, 36, 36, 191, 0, 0, 2, 0, 40, 255, 244, 3, 120, 2, 107, 0, 28, 0, 39, 0, 64, 64, 61, 0,
    2, 10, 1, 8, 6, 2, 8, 105, 9, 1, 6, 5, 1, 0, 7, 6, 0, 103, 0, 7, 0, 3, 4, 7, 3, 105, 0, 4, 4,
    1, 97, 0, 1, 1, 56, 1, 78, 29, 29, 0, 0, 29, 39, 29, 38, 34, 32, 0, 28, 0, 28, 18, 34, 21, 37,
    35, 17, 11, 9, 28, 43, 1, 21, 35, 14, 2, 35, 34, 38, 53, 52, 54, 54, 51, 50, 22, 22, 21, 20, 6,
    7, 22, 22, 51, 50, 54, 55, 35, 53, 36, 6, 6, 21, 21, 54, 54, 53, 52, 38, 35, 3, 120, 112, 9,
    100, 182, 128, 154, 163, 68, 118, 74, 56, 85, 46, 179, 167, 14, 105, 97, 142, 173, 16, 104,
    254, 178, 74, 40, 137, 116, 47, 44, 1, 221, 76, 112, 187, 114, 170, 155, 92, 139, 75, 43, 73,
    46, 100, 109, 9, 89, 84, 179, 156, 76, 66, 56, 103, 69, 6, 10, 76, 64, 39, 45, 0, 0, 1, 0, 90,
    255, 41, 2, 82, 2, 177, 0, 13, 0, 38, 64, 35, 6, 5, 2, 1, 4, 1, 73, 0, 1, 0, 1, 134, 0, 0, 0,
    2, 95, 3, 1, 2, 2, 80, 0, 78, 0, 0, 0, 13, 0, 12, 19, 19, 4, 11, 24, 43, 1, 17, 7, 17, 35, 17,
    7, 17, 38, 38, 53, 52, 54, 51, 2, 82, 83, 114, 83, 113, 111, 132, 114, 2, 177, 252, 133, 13, 3,
    63, 252, 206, 13, 1, 241, 6, 110, 88, 97, 106, 0, 2, 0, 70, 255, 185, 1, 207, 2, 165, 0, 47, 0,
    64, 0, 86, 64, 19, 31, 1, 3, 2, 61, 52, 47, 32, 23, 7, 6, 1, 3, 6, 1, 0, 1, 3, 76, 75, 176, 42,
    80, 88, 64, 18, 0, 1, 0, 0, 1, 0, 101, 0, 3, 3, 2, 97, 0, 2, 2, 80, 3, 78, 27, 64, 24, 0, 2, 0,
    3, 1, 2, 3, 105, 0, 1, 0, 0, 1, 89, 0, 1, 1, 0, 97, 0, 0, 1, 0, 81, 89, 64, 9, 36, 34, 30, 28,
    36, 35, 4, 11, 24, 43, 36, 21, 20, 6, 35, 34, 39, 55, 22, 22, 51, 50, 54, 53, 52, 38, 38, 39,
    38, 38, 53, 52, 54, 55, 38, 38, 53, 52, 54, 51, 50, 23, 7, 38, 38, 35, 34, 6, 21, 20, 22, 22,
    23, 22, 22, 21, 20, 7, 38, 22, 23, 22, 23, 54, 54, 53, 52, 38, 38, 39, 38, 39, 6, 6, 21, 1,
    185, 108, 87, 97, 71, 35, 30, 65, 41, 44, 56, 20, 51, 53, 83, 72, 41, 36, 27, 26, 104, 83, 97,
    74, 35, 33, 64, 40, 45, 50, 19, 52, 51, 83, 73, 76, 228, 39, 56, 43, 36, 20, 22, 18, 45, 45,
    35, 32, 19, 22, 136, 61, 67, 79, 50, 61, 20, 19, 34, 31, 24, 30, 26, 17, 27, 64, 57, 36, 63,
    22, 18, 49, 34, 67, 77, 54, 58, 21, 20, 35, 31, 24, 31, 28, 17, 28, 66, 53, 69, 51, 114, 36,
    18, 14, 16, 18, 40, 19, 24, 31, 25, 16, 13, 14, 19, 42, 19, 0, 0, 3, 0, 92, 0, 121, 2, 206, 2,
    236, 0, 15, 0, 31, 0, 56, 0, 99, 177, 6, 100, 68, 64, 88, 34, 1, 4, 7, 46, 35, 2, 5, 4, 47, 1,
    6, 5, 3, 76, 8, 1, 1, 9, 1, 3, 7, 1, 3, 105, 10, 1, 7, 0, 4, 5, 7, 4, 105, 0, 5, 0, 6, 2, 5, 6,
    105, 0, 2, 0, 0, 2, 89, 0, 2, 2, 0, 97, 0, 0, 2, 0, 81, 32, 32, 16, 16, 0, 0, 32, 56, 32, 55,
    50, 48, 44, 42, 38, 36, 16, 31, 16, 30, 24, 22, 0, 15, 0, 14, 38, 11, 11, 23, 43, 177, 6, 0,
    68, 0, 22, 22, 21, 20, 6, 6, 35, 34, 38, 38, 53, 52, 54, 54, 51, 14, 2, 21, 20, 22, 22, 51, 50,
    54, 54, 53, 52, 38, 38, 35, 22, 22, 23, 7, 38, 35, 34, 6, 21, 20, 22, 51, 50, 54, 55, 23, 6,
    35, 34, 38, 53, 52, 54, 54, 51, 1, 236, 143, 83, 83, 143, 86, 86, 144, 84, 84, 144, 86, 72,
    115, 66, 66, 115, 72, 71, 115, 66, 66, 115, 71, 38, 54, 27, 35, 38, 40, 41, 50, 49, 42, 25, 39,
    20, 32, 52, 67, 74, 90, 44, 74, 45, 2, 236, 81, 143, 90, 90, 143, 80, 80, 143, 90, 90, 143, 81,
    52, 66, 120, 76, 76, 118, 66, 66, 118, 76, 76, 120, 66, 71, 20, 20, 47, 27, 64, 66, 63, 64, 15,
    16, 48, 46, 100, 90, 60, 86, 44, 0, 4, 0, 67, 0, 238, 2, 62, 2, 238, 0, 15, 0, 31, 0, 44, 0,
    52, 0, 99, 177, 6, 100, 68, 64, 88, 34, 1, 5, 8, 1, 76, 6, 1, 4, 5, 3, 5, 4, 3, 128, 10, 1, 1,
    0, 2, 7, 1, 2, 105, 0, 7, 0, 9, 8, 7, 9, 105, 0, 8, 0, 5, 4, 8, 5, 103, 11, 1, 3, 0, 0, 3, 89,
    11, 1, 3, 3, 0, 97, 0, 0, 3, 0, 81, 16, 16, 0, 0, 52, 50, 47, 45, 43, 41, 40, 39, 38, 37, 36,
    35, 16, 31, 16, 30, 24, 22, 0, 15, 0, 14, 38, 12, 11, 23, 43, 177, 6, 0, 68, 0, 22, 22, 21, 20,
    6, 6, 35, 34, 38, 38, 53, 52, 54, 54, 51, 18, 54, 54, 53, 52, 38, 38, 35, 34, 6, 6, 21, 20, 22,
    22, 51, 54, 6, 7, 23, 35, 39, 35, 21, 35, 17, 51, 50, 21, 7, 51, 50, 53, 52, 38, 35, 35, 1,
    134, 117, 67, 67, 117, 71, 69, 116, 67, 67, 116, 69, 58, 91, 51, 51, 91, 58, 56, 90, 51, 51,
    90, 56, 109, 36, 29, 74, 67, 61, 24, 57, 78, 122, 143, 30, 54, 27, 29, 28, 2, 238, 69, 118, 70,
    70, 117, 68, 68, 117, 70, 70, 118, 69, 254, 49, 53, 94, 59, 59, 95, 54, 54, 95, 59, 59, 94, 53,
    235, 39, 9, 115, 106, 106, 1, 20, 84, 42, 42, 21, 19, 0, 2, 0, 55, 1, 125, 1, 127, 2, 189, 0,
    15, 0, 27, 0, 56, 177, 6, 100, 68, 64, 45, 0, 0, 0, 2, 3, 0, 2, 105, 5, 1, 3, 1, 1, 3, 89, 5,
    1, 3, 3, 1, 97, 4, 1, 1, 3, 1, 81, 16, 16, 0, 0, 16, 27, 16, 26, 22, 20, 0, 15, 0, 14, 38, 6,
    11, 23, 43, 177, 6, 0, 68, 18, 38, 38, 53, 52, 54, 54, 51, 50, 22, 22, 21, 20, 6, 6, 35, 54,
    54, 53, 52, 38, 35, 34, 6, 21, 20, 22, 51, 176, 75, 46, 46, 75, 43, 43, 75, 46, 46, 75, 43, 37,
    50, 50, 37, 37, 50, 51, 36, 1, 125, 38, 73, 49, 49, 73, 38, 38, 74, 49, 49, 73, 37, 62, 50, 47,
    47, 51, 50, 47, 47, 51, 0, 0, 1, 0, 160, 255, 154, 0, 243, 3, 39, 0, 3, 0, 17, 64, 14, 0, 1, 0,
    1, 133, 0, 0, 0, 118, 17, 16, 2, 11, 24, 43, 23, 35, 17, 51, 243, 83, 83, 102, 3, 141, 0, 0, 2,
    0, 160, 255, 154, 0, 243, 3, 39, 0, 3, 0, 7, 0, 34, 64, 31, 0, 1, 0, 0, 3, 1, 0, 103, 0, 3, 2,
    2, 3, 87, 0, 3, 3, 2, 95, 0, 2, 3, 2, 79, 17, 17, 17, 16, 4, 11, 26, 43, 19, 35, 17, 51, 17,
    35, 17, 51, 243, 83, 83, 83, 83, 1, 187, 1, 108, 252, 115, 1, 108, 0, 0, 1, 0, 74, 0, 84, 1,
    71, 1, 69, 0, 11, 0, 38, 64, 35, 0, 5, 0, 2, 5, 87, 4, 1, 0, 3, 1, 1, 2, 0, 1, 103, 0, 5, 5, 2,
    95, 0, 2, 5, 2, 79, 17, 17, 17, 17, 17, 16, 6, 9, 28, 43, 55, 51, 21, 35, 21, 35, 53, 35, 53,
    51, 53, 51, 236, 91, 91, 71, 91, 91, 71, 236, 65, 87, 87, 65, 89, 0, 255, 255, 0, 74, 1, 105,
    1, 71, 2, 90, 1, 7, 0, 244, 0, 0, 1, 21, 0, 9, 177, 0, 1, 184, 1, 21, 176, 53, 43, 0, 0, 2, 0,
    74, 0, 168, 2, 214, 0, 231, 0, 3, 0, 7, 0, 29, 64, 26, 2, 1, 0, 1, 1, 0, 87, 2, 1, 0, 0, 1, 95,
    3, 1, 1, 0, 1, 79, 17, 17, 17, 16, 4, 9, 26, 43, 55, 51, 21, 35, 37, 51, 21, 35, 74, 252, 252,
    1, 144, 252, 252, 231, 63, 63, 63, 255, 255, 0, 74, 1, 189, 2, 214, 1, 252, 1, 7, 0, 246, 0, 0,
    1, 21, 0, 9, 177, 0, 2, 184, 1, 21, 176, 53, 43, 0, 0, 2, 254, 157, 2, 142, 255, 226, 3, 0, 0,
    11, 0, 23, 0, 52, 177, 6, 100, 68, 64, 41, 5, 3, 4, 3, 1, 0, 0, 1, 89, 5, 3, 4, 3, 1, 1, 0, 97,
    2, 1, 0, 1, 0, 81, 12, 12, 0, 0, 12, 23, 12, 22, 18, 16, 0, 11, 0, 10, 36, 6, 11, 23, 43, 177,
    6, 0, 68, 0, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51, 50, 22, 21, 20, 6, 35, 34, 38, 53, 52,
    54, 51, 254, 239, 33, 33, 24, 25, 33, 33, 25, 234, 33, 33, 25, 24, 33, 33, 24, 3, 0, 33, 24,
    24, 33, 33, 24, 24, 33, 33, 24, 24, 33, 33, 24, 24, 33, 0, 255, 255, 254, 157, 3, 12, 255, 226,
    3, 126, 1, 6, 0, 248, 0, 126, 0, 8, 177, 0, 2, 176, 126, 176, 53, 43, 0, 1, 255, 97, 2, 143,
    255, 226, 3, 12, 0, 11, 0, 39, 177, 6, 100, 68, 64, 28, 2, 1, 1, 0, 0, 1, 89, 2, 1, 1, 1, 0,
    97, 0, 0, 1, 0, 81, 0, 0, 0, 11, 0, 10, 36, 3, 11, 23, 43, 177, 6, 0, 68, 2, 22, 21, 20, 6, 35,
    34, 38, 53, 52, 54, 51, 66, 36, 36, 29, 28, 36, 36, 28, 3, 12, 36, 27, 27, 35, 35, 27, 27, 36,
    0, 0, 1, 254, 242, 2, 126, 255, 226, 3, 33, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 3, 7, 39, 55, 30,
    28, 212, 41, 2, 175, 49, 86, 77, 0, 0, 1, 254, 242, 2, 243, 255, 226, 3, 143, 0, 3, 0, 6, 179,
    3, 1, 1, 50, 43, 3, 7, 39, 55, 30, 24, 216, 39, 3, 36, 49, 79, 77, 0, 0, 1, 254, 242, 2, 126,
    255, 226, 3, 33, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 3, 7, 39, 55, 30, 212, 28, 199, 2, 212, 86,
    49, 114, 0, 0, 1, 254, 242, 2, 243, 255, 226, 3, 143, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 3, 7,
    39, 55, 30, 216, 24, 200, 3, 66, 79, 49, 107, 0, 0, 1, 255, 49, 2, 222, 255, 226, 3, 158, 0, 3,
    0, 6, 179, 3, 1, 1, 50, 43, 3, 7, 39, 55, 30, 132, 45, 105, 3, 111, 145, 28, 164, 0, 0, 1, 255,
    49, 2, 222, 255, 226, 3, 158, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 3, 7, 39, 55, 30, 132, 45, 105,
    3, 111, 145, 28, 164, 0, 0, 1, 255, 50, 2, 85, 255, 226, 3, 29, 0, 3, 0, 6, 179, 3, 1, 1, 50,
    43, 3, 7, 39, 55, 30, 131, 45, 104, 2, 238, 153, 28, 172, 0, 0, 1, 255, 50, 2, 85, 255, 226, 3,
    29, 0, 3, 0, 6, 179, 3, 1, 1, 50, 43, 3, 7, 39, 55, 30, 131, 45, 104, 2, 238, 153, 28, 172, 0,
    0, 1, 254, 150, 2, 122, 255, 226, 3, 24, 0, 6, 0, 26, 177, 6, 100, 68, 64, 15, 6, 5, 4, 3, 4,
    0, 73, 0, 0, 0, 118, 17, 1, 11, 23, 43, 177, 6, 0, 68, 1, 55, 51, 23, 7, 39, 7, 254, 150, 135,
    61, 136, 40, 126, 127, 2, 167, 113, 113, 45, 84, 84, 0, 1, 254, 150, 2, 247, 255, 226, 3, 146,
    0, 6, 0, 18, 64, 15, 6, 5, 4, 3, 4, 0, 73, 0, 0, 0, 118, 17, 1, 9, 23, 43, 1, 55, 51, 23, 7,
    39, 7, 254, 150, 136, 61, 135, 39, 127, 126, 3, 36, 110, 110, 45, 81, 81, 0, 2, 254, 254, 2,
    112, 255, 226, 3, 68, 0, 11, 0, 23, 0, 55, 177, 6, 100, 68, 64, 44, 4, 1, 1, 5, 1, 3, 2, 1, 3,
    105, 0, 2, 0, 0, 2, 89, 0, 2, 2, 0, 97, 0, 0, 2, 0, 81, 12, 12, 0, 0, 12, 23, 12, 22, 18, 16,
    0, 11, 0, 10, 36, 6, 11, 23, 43, 177, 6, 0, 68, 2, 22, 21, 20, 6, 35, 34, 38, 53, 52, 54, 51,
    6, 6, 21, 20, 22, 51, 50, 54, 53, 52, 38, 35, 94, 64, 64, 50, 50, 64, 64, 50, 25, 28, 28, 25,
    24, 29, 28, 25, 3, 68, 61, 45, 45, 61, 61, 45, 45, 61, 50, 30, 26, 26, 30, 30, 26, 26, 30, 255,
    255, 254, 254, 2, 238, 255, 226, 3, 194, 1, 6, 1, 5, 0, 126, 0, 8, 177, 0, 2, 176, 126, 176,
    53, 43, 0, 1, 254, 148, 2, 144, 255, 226, 3, 6, 0, 24, 0, 60, 177, 6, 100, 68, 64, 49, 21, 20,
    2, 2, 1, 8, 7, 2, 3, 0, 2, 76, 0, 2, 0, 3, 2, 89, 0, 1, 0, 0, 3, 1, 0, 105, 0, 2, 2, 3, 97, 4,
    1, 3, 2, 3, 81, 0, 0, 0, 24, 0, 23, 36, 37, 35, 5, 11, 25, 43, 177, 6, 0, 68, 2, 39, 38, 38,
    35, 34, 6, 7, 39, 54, 54, 51, 50, 22, 23, 22, 22, 51, 50, 54, 55, 23, 6, 6, 35, 171, 36, 14,
    22, 12, 16, 24, 13, 56, 19, 55, 35, 20, 31, 18, 14, 21, 12, 15, 24, 14, 56, 19, 56, 34, 2, 144,
    26, 11, 11, 22, 24, 28, 40, 48, 14, 13, 10, 11, 21, 23, 28, 42, 44, 0, 255, 255, 254, 148, 3,
    14, 255, 226, 3, 132, 1, 6, 1, 7, 0, 126, 0, 8, 177, 0, 1, 176, 126, 176, 53, 43, 0, 1, 254,
    209, 2, 155, 255, 226, 2, 224, 0, 3, 0, 38, 177, 6, 100, 68, 64, 27, 0, 0, 1, 1, 0, 87, 0, 0,
    0, 1, 95, 2, 1, 1, 0, 1, 79, 0, 0, 0, 3, 0, 3, 17, 3, 11, 23, 43, 177, 6, 0, 68, 1, 53, 33, 21,
    254, 209, 1, 17, 2, 155, 69, 69, 0, 1, 255, 11, 255, 15, 255, 226, 0, 16, 0, 20, 0, 56, 177, 6,
    100, 68, 64, 45, 0, 1, 2, 3, 10, 1, 1, 2, 9, 1, 0, 1, 3, 76, 0, 3, 0, 2, 1, 3, 2, 105, 0, 1, 0,
    0, 1, 89, 0, 1, 1, 0, 97, 0, 0, 1, 0, 81, 17, 20, 36, 37, 4, 11, 26, 43, 177, 6, 0, 68, 7, 22,
    22, 21, 20, 6, 35, 34, 38, 39, 55, 22, 51, 50, 54, 53, 52, 38, 35, 55, 51, 123, 48, 45, 70, 54,
    28, 48, 15, 25, 30, 33, 23, 27, 42, 47, 14, 59, 56, 4, 47, 34, 48, 52, 13, 11, 52, 16, 19, 21,
    21, 21, 115, 0, 255, 255, 0, 30, 2, 126, 1, 14, 3, 33, 0, 3, 0, 253, 1, 44, 0, 0, 255, 255, 0,
    30, 2, 243, 1, 14, 3, 143, 0, 3, 0, 254, 1, 44, 0, 0, 255, 255, 0, 30, 2, 222, 0, 207, 3, 158,
    0, 3, 1, 0, 0, 237, 0, 0, 255, 255, 0, 30, 2, 85, 0, 206, 3, 29, 0, 3, 1, 2, 0, 236, 0, 0, 255,
    255, 0, 30, 2, 85, 0, 206, 3, 29, 0, 3, 1, 2, 0, 236, 0, 0, 255, 255, 0, 30, 255, 15, 0, 245,
    0, 16, 0, 3, 1, 10, 1, 19, 0, 0, 255, 255, 0, 30, 255, 15, 0, 245, 0, 16, 0, 3, 1, 10, 1, 19,
    0, 0, 255, 255, 0, 30, 2, 142, 1, 99, 3, 0, 0, 3, 0, 248, 1, 129, 0, 0, 255, 255, 0, 30, 3, 12,
    1, 99, 3, 126, 1, 7, 0, 248, 1, 129, 0, 126, 0, 8, 177, 0, 2, 176, 126, 176, 53, 43, 255, 255,
    0, 30, 2, 126, 1, 14, 3, 33, 0, 3, 0, 251, 1, 44, 0, 0, 255, 255, 0, 30, 2, 243, 1, 14, 3, 143,
    0, 3, 0, 252, 1, 44, 0, 0, 255, 255, 0, 30, 2, 155, 1, 47, 2, 224, 0, 3, 1, 9, 1, 77, 0, 0,
    255, 255, 0, 30, 3, 25, 1, 47, 3, 94, 1, 7, 1, 9, 1, 77, 0, 126, 0, 8, 177, 0, 1, 176, 126,
    176, 53, 43, 0, 0, 0, 28, 1, 86, 0, 1, 0, 0, 0, 0, 0, 0, 0, 152, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1,
    0, 14, 0, 152, 0, 1, 0, 0, 0, 0, 0, 2, 0, 7, 0, 166, 0, 1, 0, 0, 0, 0, 0, 3, 0, 14, 0, 152, 0,
    1, 0, 0, 0, 0, 0, 4, 0, 14, 0, 152, 0, 1, 0, 0, 0, 0, 0, 5, 0, 13, 0, 173, 0, 1, 0, 0, 0, 0, 0,
    6, 0, 13, 0, 186, 0, 1, 0, 0, 0, 0, 0, 7, 0, 52, 0, 199, 0, 1, 0, 0, 0, 0, 0, 8, 0, 59, 0, 251,
    0, 1, 0, 0, 0, 0, 0, 9, 0, 59, 0, 251, 0, 1, 0, 0, 0, 0, 0, 11, 0, 24, 1, 54, 0, 1, 0, 0, 0, 0,
    0, 12, 0, 24, 1, 54, 0, 1, 0, 0, 0, 0, 0, 13, 0, 58, 1, 78, 0, 1, 0, 0, 0, 0, 0, 14, 0, 26, 1,
    136, 0, 3, 0, 1, 4, 9, 0, 0, 1, 48, 1, 162, 0, 3, 0, 1, 4, 9, 0, 1, 0, 28, 2, 210, 0, 3, 0, 1,
    4, 9, 0, 2, 0, 14, 2, 238, 0, 3, 0, 1, 4, 9, 0, 3, 0, 28, 2, 210, 0, 3, 0, 1, 4, 9, 0, 4, 0,
    28, 2, 210, 0, 3, 0, 1, 4, 9, 0, 5, 0, 26, 2, 252, 0, 3, 0, 1, 4, 9, 0, 6, 0, 26, 3, 22, 0, 3,
    0, 1, 4, 9, 0, 7, 0, 104, 3, 48, 0, 3, 0, 1, 4, 9, 0, 8, 0, 118, 3, 152, 0, 3, 0, 1, 4, 9, 0,
    9, 0, 118, 3, 152, 0, 3, 0, 1, 4, 9, 0, 11, 0, 48, 4, 14, 0, 3, 0, 1, 4, 9, 0, 12, 0, 48, 4,
    14, 0, 3, 0, 1, 4, 9, 0, 13, 0, 116, 4, 62, 0, 3, 0, 1, 4, 9, 0, 14, 0, 52, 4, 178, 68, 105,
    103, 105, 116, 105, 122, 101, 100, 32, 100, 97, 116, 97, 32, 99, 111, 112, 121, 114, 105, 103,
    104, 116, 32, 50, 48, 49, 50, 45, 50, 48, 49, 56, 44, 32, 84, 104, 101, 32, 77, 111, 122, 105,
    108, 108, 97, 32, 70, 111, 117, 110, 100, 97, 116, 105, 111, 110, 32, 97, 110, 100, 32, 84,
    101, 108, 101, 102, 111, 110, 105, 99, 97, 32, 83, 46, 65, 46, 44, 32, 98, 66, 111, 120, 32,
    84, 121, 112, 101, 32, 71, 109, 98, 72, 32, 97, 110, 100, 32, 67, 97, 114, 114, 111, 105, 115,
    32, 67, 111, 114, 112, 111, 114, 97, 116, 101, 32, 71, 98, 82, 44, 32, 119, 105, 116, 104, 32,
    82, 101, 115, 101, 114, 118, 101, 100, 32, 70, 111, 110, 116, 32, 78, 97, 109, 101, 32, 34, 70,
    105, 114, 97, 34, 84, 111, 111, 108, 66, 111, 120, 32, 76, 97, 98, 101, 108, 115, 82, 101, 103,
    117, 108, 97, 114, 86, 101, 114, 115, 105, 111, 110, 32, 52, 46, 51, 48, 49, 84, 111, 111, 108,
    66, 111, 120, 76, 97, 98, 101, 108, 115, 70, 105, 114, 97, 32, 83, 97, 110, 115, 32, 105, 115,
    32, 97, 32, 116, 114, 97, 100, 101, 109, 97, 114, 107, 32, 111, 102, 32, 84, 104, 101, 32, 77,
    111, 122, 105, 108, 108, 97, 32, 67, 111, 114, 112, 111, 114, 97, 116, 105, 111, 110, 46, 98,
    66, 111, 120, 32, 84, 121, 112, 101, 32, 71, 109, 98, 72, 32, 38, 32, 67, 97, 114, 114, 111,
    105, 115, 32, 67, 111, 114, 112, 111, 114, 97, 116, 101, 32, 71, 98, 82, 32, 38, 32, 69, 100,
    101, 110, 115, 112, 105, 101, 107, 101, 114, 109, 97, 110, 110, 32, 65, 71, 104, 116, 116, 112,
    115, 58, 47, 47, 119, 119, 119, 46, 98, 98, 111, 120, 116, 121, 112, 101, 46, 99, 111, 109, 76,
    105, 99, 101, 110, 115, 101, 100, 32, 117, 110, 100, 101, 114, 32, 116, 104, 101, 32, 79, 112,
    101, 110, 32, 70, 111, 110, 116, 32, 76, 105, 99, 101, 110, 115, 101, 44, 32, 118, 101, 114,
    115, 105, 111, 110, 32, 49, 46, 49, 32, 111, 114, 32, 108, 97, 116, 101, 114, 104, 116, 116,
    112, 58, 47, 47, 115, 99, 114, 105, 112, 116, 115, 46, 115, 105, 108, 46, 111, 114, 103, 47,
    79, 70, 76, 0, 68, 0, 105, 0, 103, 0, 105, 0, 116, 0, 105, 0, 122, 0, 101, 0, 100, 0, 32, 0,
    100, 0, 97, 0, 116, 0, 97, 0, 32, 0, 99, 0, 111, 0, 112, 0, 121, 0, 114, 0, 105, 0, 103, 0,
    104, 0, 116, 0, 32, 0, 50, 0, 48, 0, 49, 0, 50, 0, 45, 0, 50, 0, 48, 0, 49, 0, 56, 0, 44, 0,
    32, 0, 84, 0, 104, 0, 101, 0, 32, 0, 77, 0, 111, 0, 122, 0, 105, 0, 108, 0, 108, 0, 97, 0, 32,
    0, 70, 0, 111, 0, 117, 0, 110, 0, 100, 0, 97, 0, 116, 0, 105, 0, 111, 0, 110, 0, 32, 0, 97, 0,
    110, 0, 100, 0, 32, 0, 84, 0, 101, 0, 108, 0, 101, 0, 102, 0, 111, 0, 110, 0, 105, 0, 99, 0,
    97, 0, 32, 0, 83, 0, 46, 0, 65, 0, 46, 0, 44, 0, 32, 0, 98, 0, 66, 0, 111, 0, 120, 0, 32, 0,
    84, 0, 121, 0, 112, 0, 101, 0, 32, 0, 71, 0, 109, 0, 98, 0, 72, 0, 32, 0, 97, 0, 110, 0, 100,
    0, 32, 0, 67, 0, 97, 0, 114, 0, 114, 0, 111, 0, 105, 0, 115, 0, 32, 0, 67, 0, 111, 0, 114, 0,
    112, 0, 111, 0, 114, 0, 97, 0, 116, 0, 101, 0, 32, 0, 71, 0, 98, 0, 82, 0, 44, 0, 32, 0, 119,
    0, 105, 0, 116, 0, 104, 0, 32, 0, 82, 0, 101, 0, 115, 0, 101, 0, 114, 0, 118, 0, 101, 0, 100,
    0, 32, 0, 70, 0, 111, 0, 110, 0, 116, 0, 32, 0, 78, 0, 97, 0, 109, 0, 101, 0, 32, 0, 34, 0, 70,
    0, 105, 0, 114, 0, 97, 0, 34, 0, 84, 0, 111, 0, 111, 0, 108, 0, 66, 0, 111, 0, 120, 0, 32, 0,
    76, 0, 97, 0, 98, 0, 101, 0, 108, 0, 115, 0, 82, 0, 101, 0, 103, 0, 117, 0, 108, 0, 97, 0, 114,
    0, 86, 0, 101, 0, 114, 0, 115, 0, 105, 0, 111, 0, 110, 0, 32, 0, 52, 0, 46, 0, 51, 0, 48, 0,
    49, 0, 84, 0, 111, 0, 111, 0, 108, 0, 66, 0, 111, 0, 120, 0, 76, 0, 97, 0, 98, 0, 101, 0, 108,
    0, 115, 0, 70, 0, 105, 0, 114, 0, 97, 0, 32, 0, 83, 0, 97, 0, 110, 0, 115, 0, 32, 0, 105, 0,
    115, 0, 32, 0, 97, 0, 32, 0, 116, 0, 114, 0, 97, 0, 100, 0, 101, 0, 109, 0, 97, 0, 114, 0, 107,
    0, 32, 0, 111, 0, 102, 0, 32, 0, 84, 0, 104, 0, 101, 0, 32, 0, 77, 0, 111, 0, 122, 0, 105, 0,
    108, 0, 108, 0, 97, 0, 32, 0, 67, 0, 111, 0, 114, 0, 112, 0, 111, 0, 114, 0, 97, 0, 116, 0,
    105, 0, 111, 0, 110, 0, 46, 0, 98, 0, 66, 0, 111, 0, 120, 0, 32, 0, 84, 0, 121, 0, 112, 0, 101,
    0, 32, 0, 71, 0, 109, 0, 98, 0, 72, 0, 32, 0, 38, 0, 32, 0, 67, 0, 97, 0, 114, 0, 114, 0, 111,
    0, 105, 0, 115, 0, 32, 0, 67, 0, 111, 0, 114, 0, 112, 0, 111, 0, 114, 0, 97, 0, 116, 0, 101, 0,
    32, 0, 71, 0, 98, 0, 82, 0, 32, 0, 38, 0, 32, 0, 69, 0, 100, 0, 101, 0, 110, 0, 115, 0, 112, 0,
    105, 0, 101, 0, 107, 0, 101, 0, 114, 0, 109, 0, 97, 0, 110, 0, 110, 0, 32, 0, 65, 0, 71, 0,
    104, 0, 116, 0, 116, 0, 112, 0, 115, 0, 58, 0, 47, 0, 47, 0, 119, 0, 119, 0, 119, 0, 46, 0, 98,
    0, 98, 0, 111, 0, 120, 0, 116, 0, 121, 0, 112, 0, 101, 0, 46, 0, 99, 0, 111, 0, 109, 0, 76, 0,
    105, 0, 99, 0, 101, 0, 110, 0, 115, 0, 101, 0, 100, 0, 32, 0, 117, 0, 110, 0, 100, 0, 101, 0,
    114, 0, 32, 0, 116, 0, 104, 0, 101, 0, 32, 0, 79, 0, 112, 0, 101, 0, 110, 0, 32, 0, 70, 0, 111,
    0, 110, 0, 116, 0, 32, 0, 76, 0, 105, 0, 99, 0, 101, 0, 110, 0, 115, 0, 101, 0, 44, 0, 32, 0,
    118, 0, 101, 0, 114, 0, 115, 0, 105, 0, 111, 0, 110, 0, 32, 0, 49, 0, 46, 0, 49, 0, 32, 0, 111,
    0, 114, 0, 32, 0, 108, 0, 97, 0, 116, 0, 101, 0, 114, 0, 104, 0, 116, 0, 116, 0, 112, 0, 58, 0,
    47, 0, 47, 0, 115, 0, 99, 0, 114, 0, 105, 0, 112, 0, 116, 0, 115, 0, 46, 0, 115, 0, 105, 0,
    108, 0, 46, 0, 111, 0, 114, 0, 103, 0, 47, 0, 79, 0, 70, 0, 76, 0, 3, 0, 0, 0, 0, 0, 0, 255,
    181, 0, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 255, 255,
    0, 15, 0, 1, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 2, 0, 7, 0, 2, 0, 89, 0, 1, 0, 91, 0, 97, 0, 1,
    0, 99, 0, 118, 0, 1, 0, 120, 0, 133, 0, 1, 0, 134, 0, 141, 0, 2, 0, 216, 0, 216, 0, 1, 0, 232,
    0, 232, 0, 1, 0, 0, 0, 1, 0, 0, 0, 10, 0, 48, 0, 64, 0, 4, 68, 70, 76, 84, 0, 26, 99, 121, 114,
    108, 0, 26, 103, 114, 101, 107, 0, 26, 108, 97, 116, 110, 0, 26, 0, 4, 0, 0, 0, 0, 255, 255, 0,
    1, 0, 0, 0, 1, 107, 101, 114, 110, 0, 8, 0, 0, 0, 2, 0, 0, 0, 1, 0, 2, 0, 6, 0, 42, 0, 9, 0, 8,
    0, 3, 0, 12, 0, 20, 0, 28, 0, 1, 0, 2, 0, 0, 0, 100, 0, 1, 0, 2, 0, 0, 4, 38, 0, 1, 0, 2, 0, 0,
    9, 10, 0, 9, 0, 8, 0, 7, 0, 20, 0, 28, 0, 36, 0, 44, 0, 52, 0, 60, 0, 68, 0, 1, 0, 2, 0, 0, 17,
    8, 0, 1, 0, 2, 0, 0, 17, 98, 0, 1, 0, 2, 0, 0, 31, 204, 0, 1, 0, 2, 0, 0, 36, 30, 0, 1, 0, 2,
    0, 0, 46, 90, 0, 1, 0, 2, 0, 0, 48, 222, 0, 1, 0, 2, 0, 0, 59, 96, 0, 2, 2, 164, 0, 4, 0, 0, 2,
    194, 2, 246, 0, 10, 0, 33, 0, 0, 255, 216, 255, 236, 255, 156, 255, 236, 255, 236, 255, 187,
    255, 216, 255, 176, 255, 226, 255, 216, 255, 206, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 10,
    255, 236, 255, 196, 255, 236, 0, 0, 0, 0, 0, 0, 255, 207, 255, 206, 255, 206, 255, 226, 255,
    236, 255, 236, 255, 216, 255, 226, 255, 156, 255, 236, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 255, 206, 0, 0, 255,
    246, 255, 226, 0, 0, 255, 216, 255, 226, 0, 0, 255, 226, 0, 0, 0, 0, 255, 236, 255, 236, 255,
    206, 0, 0, 0, 0, 255, 236, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 206, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 255, 156, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 186, 0, 0, 255, 166, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    156, 0, 0, 255, 86, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 156, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    186, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 246, 255, 236, 0, 0, 255, 216, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 255, 221, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 255, 206, 0, 0, 255, 196, 0, 0, 0, 0, 255, 196, 0, 0, 255, 196, 0, 0, 0, 0, 255, 226, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 255, 216, 0, 0, 0, 0, 255, 226,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 255, 206, 255, 221, 255,
    236, 255, 216, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0,
    0, 255, 226, 255, 236, 255, 216, 0, 0, 255, 236, 255, 236, 255, 226, 255, 226, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 255, 226, 0, 0, 255, 236, 255, 241, 255, 226, 0, 0, 255, 246,
    0, 0, 255, 216, 0, 0, 255, 246, 255, 226, 255, 241, 255, 241, 255, 196, 255, 241, 0, 4, 255,
    236, 255, 216, 255, 236, 0, 20, 0, 0, 255, 236, 255, 226, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 1, 0, 13, 0, 219, 0, 220, 0, 223, 0, 225, 0, 226, 0, 227, 0, 233, 0, 234, 0, 235, 0,
    236, 0, 238, 0, 239, 0, 241, 0, 1, 0, 219, 0, 23, 0, 8, 0, 9, 0, 0, 0, 0, 0, 5, 0, 0, 0, 5, 0,
    5, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 0, 2, 0, 0, 0, 1, 0, 0, 0, 7, 0, 3, 0, 0, 0, 4, 0,
    1, 0, 145, 0, 103, 0, 26, 0, 6, 0, 15, 0, 14, 0, 4, 0, 0, 0, 25, 0, 9, 0, 12, 0, 5, 0, 17, 0,
    17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18,
    0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 0, 0, 18, 0, 18, 0, 18, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 22, 0, 0, 0, 8, 0, 0, 0, 0, 0, 1, 0, 0, 0, 10, 0, 3, 0, 32, 0, 29, 0, 30,
    0, 27, 0, 31, 0, 28, 0, 0, 0, 0, 0, 16, 0, 21, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 17, 0, 18, 0,
    17, 0, 18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 13, 0, 11, 0, 0, 0, 0, 0, 24, 0, 0, 0, 24, 0, 24, 0, 24,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7, 0, 2, 0, 19, 0, 23, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    0, 0, 17, 0, 18, 0, 17, 0, 18, 0, 2, 3, 200, 0, 4, 0, 0, 3, 234, 4, 24, 0, 14, 0, 34, 0, 0, 0,
    4, 255, 226, 0, 9, 255, 226, 255, 236, 0, 4, 255, 236, 0, 9, 255, 176, 0, 9, 255, 176, 255,
    236, 0, 4, 0, 9, 255, 156, 0, 4, 255, 226, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 176, 255, 226, 0, 0, 255, 236, 255,
    226, 255, 216, 0, 0, 255, 207, 0, 0, 255, 216, 0, 0, 0, 0, 255, 226, 0, 0, 0, 0, 255, 216, 0,
    0, 255, 186, 255, 196, 255, 236, 255, 136, 255, 206, 255, 166, 255, 196, 255, 176, 255, 236, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0,
    0, 0, 0, 255, 227, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 206, 0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 255, 236, 255, 220, 0, 0, 0, 0, 255,
    226, 0, 0, 255, 226, 0, 0, 0, 0, 255, 246, 255, 241, 0, 0, 255, 216, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 216, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 255, 206, 255, 236, 255, 206, 255, 226, 0, 0, 255,
    211, 255, 211, 255, 216, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216, 0, 0, 0, 0, 0, 0, 255,
    236, 0, 0, 255, 139, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 255, 248, 255, 248, 255, 176, 0, 0, 0, 0, 0, 0, 255,
    231, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 255, 236, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 255, 241, 255, 231, 0, 0, 255, 226, 0, 0, 255,
    156, 0, 0, 255, 176, 0, 0, 0, 0, 0, 0, 255, 156, 0, 0, 255, 191, 0, 9, 255, 216, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 255, 220, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216,
    255, 226, 255, 226, 255, 206, 255, 206, 255, 236, 255, 236, 255, 176, 255, 220, 255, 216, 0, 0,
    0, 0, 255, 236, 255, 236, 0, 0, 0, 0, 255, 206, 255, 196, 255, 226, 255, 236, 255, 156, 0, 0,
    0, 0, 255, 216, 255, 156, 255, 236, 255, 227, 255, 236, 255, 236, 255, 236, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 255, 206, 0, 0, 255, 206, 255, 196, 255, 216, 255, 236, 255, 196, 255, 156, 0, 0,
    255, 136, 255, 206, 255, 226, 255, 216, 255, 136, 0, 0, 255, 176, 0, 0, 255, 206, 255, 226, 0,
    0, 0, 0, 0, 0, 255, 236, 255, 196, 255, 226, 255, 216, 255, 231, 0, 0, 255, 246, 0, 0, 0, 0, 0,
    0, 0, 0, 255, 156, 255, 226, 0, 0, 255, 136, 255, 216, 0, 0, 0, 0, 255, 156, 0, 4, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 255, 246, 255, 196, 255, 236, 255, 176, 255, 226, 255, 226, 255, 136, 255,
    156, 0, 0, 255, 176, 255, 176, 255, 226, 0, 0, 255, 236, 0, 0, 255, 226, 0, 9, 0, 9, 0, 9, 0,
    1, 0, 15, 0, 187, 0, 188, 0, 189, 0, 190, 0, 192, 0, 193, 0, 194, 0, 195, 0, 196, 0, 198, 0,
    200, 0, 204, 0, 205, 0, 206, 0, 240, 0, 1, 0, 187, 0, 20, 0, 4, 0, 5, 0, 10, 0, 11, 0, 0, 0, 0,
    0, 8, 0, 12, 0, 1, 0, 9, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 13, 0, 6, 0, 7, 0, 1, 0,
    145, 0, 103, 0, 30, 0, 8, 0, 14, 0, 13, 0, 4, 0, 0, 0, 26, 0, 10, 0, 28, 0, 6, 0, 17, 0, 17, 0,
    17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18,
    0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 18, 0, 0, 0, 18, 0, 18, 0, 18, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 3, 0, 29, 0, 25, 0, 9, 0, 0, 0, 1, 0, 7, 0, 11, 0, 21, 0, 0, 0, 33, 0, 0, 0, 31,
    0, 0, 0, 32, 0, 0, 0, 0, 0, 15, 0, 5, 0, 27, 0, 0, 0, 0, 0, 0, 0, 0, 0, 17, 0, 18, 0, 17, 0,
    18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 12, 0, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 24, 0, 2, 0, 19, 0, 20, 0, 0, 0, 0, 0, 22, 0, 1, 0, 23, 0, 0, 0, 0, 0, 17,
    0, 18, 0, 17, 0, 18, 0, 2, 5, 144, 0, 4, 0, 0, 5, 178, 6, 40, 0, 11, 0, 64, 0, 0, 255, 246,
    255, 246, 255, 236, 255, 246, 255, 247, 255, 216, 255, 231, 255, 239, 255, 226, 255, 236, 255,
    241, 255, 241, 255, 246, 255, 236, 255, 249, 255, 246, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 252, 255, 236, 255, 206, 255,
    236, 0, 0, 255, 196, 255, 206, 255, 236, 255, 198, 255, 206, 255, 206, 255, 232, 255, 246, 0,
    0, 255, 246, 255, 236, 0, 9, 0, 0, 0, 0, 0, 0, 255, 246, 255, 216, 0, 0, 0, 0, 255, 246, 255,
    216, 255, 251, 255, 246, 255, 236, 255, 236, 255, 239, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 255, 246, 255, 236,
    255, 251, 255, 252, 255, 222, 255, 216, 0, 0, 255, 236, 255, 236, 0, 0, 255, 241, 255, 244,
    255, 156, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 255, 216, 255, 241, 255, 246, 255, 236, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 201, 0,
    0, 0, 0, 0, 0, 255, 246, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 255, 242, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 255, 236, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 255, 238, 255, 238, 0, 0, 0, 9, 0, 0, 255, 241, 255, 156, 0, 0, 0, 0,
    255, 196, 0, 10, 255, 236, 255, 206, 255, 218, 0, 10, 255, 241, 0, 9, 0, 0, 0, 9, 0, 0, 255,
    246, 255, 226, 255, 216, 255, 246, 255, 226, 255, 206, 255, 241, 0, 0, 255, 231, 0, 20, 0, 0,
    255, 166, 255, 231, 0, 0, 255, 236, 255, 226, 255, 216, 0, 23, 255, 246, 255, 236, 255, 236,
    255, 236, 255, 231, 255, 246, 255, 236, 255, 226, 255, 226, 255, 241, 255, 244, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 206, 255, 236, 255, 246, 255, 211, 255,
    226, 255, 241, 255, 207, 255, 226, 255, 236, 255, 231, 255, 244, 255, 236, 255, 251, 255, 226,
    0, 10, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 255, 251, 0, 0, 255,
    236, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 231, 0, 0, 0, 0, 255, 231, 255, 236, 255, 246, 255,
    231, 255, 246, 0, 0, 255, 251, 255, 246, 255, 236, 0, 0, 255, 244, 0, 9, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 241, 0,
    0, 255, 236, 255, 246, 0, 0, 255, 226, 255, 236, 255, 246, 255, 231, 255, 246, 0, 0, 255, 246,
    0, 0, 0, 0, 255, 246, 255, 241, 0, 0, 0, 0, 0, 0, 255, 236, 255, 230, 0, 0, 0, 0, 0, 0, 255,
    251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 255, 246, 255, 229, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 255,
    236, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    226, 0, 0, 255, 252, 255, 236, 255, 246, 255, 246, 255, 231, 255, 236, 255, 246, 255, 236, 255,
    244, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 255, 244, 0, 0, 255,
    252, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 196, 255, 226, 0, 0, 255, 187,
    255, 176, 0, 0, 255, 196, 255, 216, 255, 206, 255, 236, 0, 0, 255, 236, 255, 246, 255, 241, 0,
    0, 0, 0, 0, 4, 0, 0, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 0, 4, 0, 0, 0, 0, 0, 9,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 10, 255, 247, 0, 0, 0, 0, 0, 4, 0, 4, 0, 0, 0, 0, 0, 4, 0, 4, 255,
    176, 0, 9, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0,
    255, 196, 0, 0, 255, 239, 255, 216, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 206, 0, 0, 0, 4, 0, 0,
    255, 231, 0, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0,
    255, 176, 0, 4, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 5, 0, 145, 0, 149, 0, 0, 0, 151, 0, 177,
    0, 5, 0, 179, 0, 181, 0, 32, 0, 211, 0, 214, 0, 35, 0, 244, 0, 247, 0, 39, 0, 2, 0, 19, 0, 145,
    0, 145, 0, 8, 0, 146, 0, 146, 0, 3, 0, 147, 0, 147, 0, 7, 0, 148, 0, 148, 0, 6, 0, 149, 0, 149,
    0, 1, 0, 151, 0, 151, 0, 5, 0, 152, 0, 152, 0, 4, 0, 154, 0, 154, 0, 2, 0, 155, 0, 164, 0, 9,
    0, 165, 0, 177, 0, 10, 0, 179, 0, 181, 0, 9, 0, 211, 0, 211, 0, 9, 0, 212, 0, 212, 0, 10, 0,
    213, 0, 213, 0, 9, 0, 214, 0, 214, 0, 10, 0, 244, 0, 244, 0, 9, 0, 245, 0, 245, 0, 10, 0, 246,
    0, 246, 0, 9, 0, 247, 0, 247, 0, 10, 0, 1, 0, 2, 0, 246, 0, 32, 0, 32, 0, 32, 0, 32, 0, 32, 0,
    32, 0, 32, 0, 32, 0, 33, 0, 0, 0, 46, 0, 46, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 46, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 46, 0, 46, 0, 46, 0, 46, 0, 46, 0, 46, 0, 46, 0, 46, 0, 46, 0, 0, 0, 0, 0, 46, 0, 0, 0, 2,
    0, 3, 0, 60, 0, 60, 0, 60, 0, 60, 0, 60, 0, 60, 0, 4, 0, 25, 0, 5, 0, 6, 0, 6, 0, 34, 0, 43, 0,
    43, 0, 43, 0, 43, 0, 43, 0, 43, 0, 43, 0, 43, 0, 43, 0, 0, 0, 53, 0, 53, 0, 53, 0, 53, 0, 53,
    0, 53, 0, 53, 0, 53, 0, 53, 0, 53, 0, 27, 0, 27, 0, 50, 0, 0, 0, 0, 0, 0, 0, 45, 0, 45, 0, 45,
    0, 45, 0, 0, 0, 45, 0, 38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 51, 0, 51, 0, 51, 0, 53, 0, 53, 0, 53, 0,
    53, 0, 53, 0, 53, 0, 53, 0, 53, 0, 53, 0, 51, 0, 0, 0, 53, 0, 51, 0, 40, 0, 0, 0, 58, 0, 55, 0,
    55, 0, 55, 0, 55, 0, 55, 0, 55, 0, 15, 0, 59, 0, 41, 0, 15, 0, 15, 0, 15, 0, 42, 0, 27, 0, 27,
    0, 27, 0, 27, 0, 27, 0, 27, 0, 27, 0, 27, 0, 0, 0, 0, 0, 0, 0, 56, 0, 9, 0, 13, 0, 31, 0, 44,
    0, 28, 0, 23, 0, 12, 0, 19, 0, 8, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0, 17, 0,
    17, 0, 17, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24, 0, 24,
    0, 24, 0, 0, 0, 24, 0, 24, 0, 24, 0, 39, 0, 39, 0, 36, 0, 36, 0, 39, 0, 37, 0, 0, 0, 10, 0, 57,
    0, 21, 0, 26, 0, 52, 0, 30, 0, 7, 0, 0, 0, 63, 0, 0, 0, 61, 0, 0, 0, 35, 0, 21, 0, 21, 0, 14,
    0, 20, 0, 29, 0, 0, 0, 0, 0, 11, 0, 11, 0, 17, 0, 24, 0, 17, 0, 24, 0, 0, 0, 53, 0, 0, 0, 2, 0,
    54, 0, 16, 0, 21, 0, 0, 0, 0, 0, 21, 0, 0, 0, 0, 0, 0, 0, 0, 0, 21, 0, 21, 0, 0, 0, 51, 0, 22,
    0, 49, 0, 47, 0, 48, 0, 0, 0, 0, 0, 62, 0, 26, 0, 18, 0, 0, 0, 0, 0, 17, 0, 24, 0, 17, 0, 24,
    0, 1, 0, 30, 0, 4, 0, 0, 0, 10, 0, 54, 0, 54, 0, 60, 0, 66, 0, 86, 0, 86, 0, 80, 0, 86, 0, 86,
    0, 92, 0, 1, 0, 10, 0, 12, 0, 13, 0, 48, 0, 49, 0, 85, 0, 86, 0, 87, 0, 134, 0, 138, 0, 204, 0,
    1, 0, 202, 255, 196, 0, 1, 0, 78, 255, 241, 0, 3, 0, 197, 0, 4, 0, 199, 0, 13, 0, 201, 0, 13,
    0, 1, 0, 183, 0, 30, 0, 1, 0, 78, 255, 254, 0, 1, 0, 130, 255, 246, 0, 2, 11, 190, 0, 4, 0, 0,
    11, 206, 12, 128, 0, 23, 0, 65, 0, 0, 255, 246, 255, 206, 255, 246, 255, 242, 255, 207, 255,
    246, 255, 226, 255, 226, 0, 9, 0, 9, 0, 4, 0, 2, 255, 236, 255, 246, 255, 246, 255, 206, 0, 4,
    255, 226, 255, 226, 255, 236, 0, 10, 255, 239, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 255, 241, 255, 232, 0, 0, 255, 246, 255, 236, 0, 0, 0,
    0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 236, 255, 216, 0, 0, 255, 236, 255, 246, 255, 226, 255,
    241, 0, 0, 255, 251, 255, 246, 255, 240, 255, 236, 255, 252, 255, 245, 255, 241, 255, 246, 255,
    236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 255, 236, 255, 246, 255, 246, 0, 0, 255, 239, 255, 231, 0, 0, 255, 236, 0, 0,
    0, 0, 0, 0, 0, 0, 255, 206, 255, 176, 255, 226, 255, 202, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0,
    255, 246, 0, 0, 0, 0, 255, 247, 255, 246, 0, 0, 255, 252, 255, 246, 255, 246, 0, 0, 0, 0, 0, 0,
    255, 241, 255, 251, 255, 246, 255, 241, 255, 236, 255, 236, 255, 201, 255, 234, 255, 226, 255,
    216, 255, 236, 255, 246, 255, 242, 255, 246, 255, 241, 255, 236, 255, 243, 255, 226, 255, 226,
    255, 239, 255, 206, 255, 226, 255, 251, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 255, 244, 0, 0, 0, 0, 0, 0, 255, 251, 255, 241, 0, 4, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    226, 255, 236, 255, 241, 255, 232, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 250,
    255, 246, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 244, 0, 0, 255, 246,
    255, 246, 0, 0, 255, 236, 255, 236, 255, 236, 0, 0, 0, 0, 0, 0, 255, 249, 255, 246, 255, 236,
    255, 251, 255, 241, 255, 242, 255, 241, 255, 236, 255, 246, 0, 0, 255, 246, 0, 4, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 239, 0, 0, 0, 0, 0, 0, 255, 251, 255, 241, 0, 0, 0, 0, 0, 0,
    0, 4, 255, 236, 0, 2, 255, 216, 255, 246, 255, 236, 255, 226, 255, 176, 0, 0, 0, 0, 0, 0, 255,
    246, 0, 0, 255, 206, 255, 186, 255, 247, 255, 236, 0, 0, 0, 0, 255, 236, 255, 236, 255, 156,
    255, 206, 0, 0, 255, 196, 255, 237, 255, 206, 255, 226, 255, 236, 255, 231, 255, 236, 255, 216,
    255, 211, 255, 226, 255, 216, 255, 246, 255, 224, 255, 246, 255, 221, 255, 221, 255, 211, 255,
    241, 255, 242, 255, 219, 255, 221, 255, 231, 255, 206, 255, 246, 0, 0, 255, 221, 255, 226, 255,
    226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 237, 0, 0, 0, 0, 255, 232, 0, 0, 0, 0, 255, 241, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 255, 227, 0, 0, 255, 246, 255, 246, 255, 239, 255, 246,
    0, 0, 0, 0, 0, 0, 255, 252, 0, 0, 0, 0, 255, 252, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 37, 0, 37, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 43, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 255, 211, 255, 173, 255, 231, 255, 178, 255, 166, 255, 236, 255, 176, 255,
    147, 0, 0, 0, 0, 0, 0, 0, 0, 255, 215, 255, 156, 255, 196, 255, 136, 0, 0, 255, 176, 255, 156,
    255, 223, 255, 241, 255, 156, 0, 0, 0, 0, 255, 237, 255, 241, 255, 216, 0, 0, 0, 0, 255, 246,
    0, 0, 255, 236, 0, 0, 0, 0, 255, 246, 255, 246, 255, 236, 0, 0, 255, 246, 255, 226, 255, 227,
    255, 231, 255, 196, 255, 236, 255, 246, 255, 246, 255, 244, 255, 246, 255, 231, 255, 241, 255,
    226, 255, 232, 255, 241, 255, 187, 255, 212, 0, 0, 255, 226, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 176, 0, 0, 0, 0, 255, 246, 255, 242, 0, 0, 255, 252, 255, 240, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 251, 255, 242, 0, 0, 255, 246, 0, 0, 255, 246, 0, 0, 0, 0,
    0, 0, 0, 0, 255, 252, 255, 241, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    221, 0, 0, 255, 251, 255, 225, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 244, 255, 236, 255, 236, 0, 0, 255, 236, 255, 231, 0, 0, 255, 246, 255, 236, 255, 247, 0,
    0, 0, 0, 255, 242, 255, 231, 0, 0, 255, 216, 0, 0, 255, 236, 0, 0, 255, 249, 255, 246, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 231, 0, 0,
    255, 236, 255, 219, 0, 0, 0, 0, 255, 206, 0, 0, 0, 0, 255, 251, 0, 0, 255, 211, 255, 241, 255,
    251, 255, 242, 255, 136, 255, 216, 0, 0, 255, 236, 255, 231, 0, 0, 255, 196, 255, 177, 255,
    227, 255, 236, 255, 246, 255, 225, 255, 219, 255, 241, 255, 156, 255, 206, 255, 236, 255, 241,
    255, 226, 255, 221, 255, 217, 255, 226, 255, 236, 0, 0, 255, 251, 255, 229, 0, 0, 0, 0, 255,
    236, 255, 236, 255, 246, 255, 236, 255, 226, 255, 223, 255, 246, 255, 251, 255, 229, 255, 251,
    255, 251, 255, 236, 0, 0, 0, 0, 0, 0, 255, 246, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 255, 247,
    255, 236, 255, 249, 255, 249, 255, 230, 0, 0, 0, 0, 255, 236, 0, 4, 0, 9, 0, 0, 0, 0, 255, 236,
    255, 232, 255, 251, 255, 242, 0, 0, 255, 236, 0, 0, 255, 241, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246,
    255, 249, 0, 0, 0, 0, 255, 249, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 255, 246, 0, 0,
    0, 0, 0, 0, 0, 0, 255, 246, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 234,
    0, 0, 255, 236, 255, 236, 0, 0, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 239,
    255, 227, 0, 0, 255, 236, 255, 246, 255, 236, 255, 246, 255, 236, 255, 251, 255, 246, 255, 252,
    255, 244, 255, 246, 255, 249, 255, 241, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 255, 251, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 255,
    221, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 0, 4, 255, 226, 0, 0, 0, 9, 255, 216, 0, 4, 255, 206,
    255, 206, 255, 236, 255, 236, 255, 196, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 255, 206, 255, 182, 255,
    242, 255, 236, 0, 0, 0, 0, 255, 236, 255, 236, 255, 206, 255, 206, 0, 0, 255, 222, 255, 236,
    255, 206, 255, 216, 255, 206, 255, 236, 0, 0, 255, 216, 255, 206, 255, 216, 255, 236, 0, 0,
    255, 226, 255, 246, 255, 226, 255, 201, 255, 206, 255, 216, 255, 216, 255, 216, 255, 216, 255,
    226, 255, 216, 255, 226, 0, 0, 0, 0, 255, 206, 255, 196, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    216, 0, 0, 255, 232, 255, 207, 0, 0, 0, 0, 255, 216, 0, 0, 0, 0, 0, 0, 0, 0, 255, 241, 0, 0,
    255, 246, 255, 222, 255, 176, 255, 222, 255, 246, 255, 206, 255, 226, 0, 0, 255, 236, 255, 206,
    255, 237, 255, 236, 255, 242, 255, 218, 255, 220, 255, 246, 255, 156, 255, 216, 255, 216, 255,
    251, 255, 242, 255, 236, 255, 236, 0, 0, 255, 241, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 255, 236, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 255, 236,
    255, 252, 255, 249, 0, 0, 255, 252, 255, 246, 0, 0, 255, 226, 255, 246, 0, 0, 0, 0, 0, 0, 255,
    251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 249, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    251, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 4, 0, 0, 0, 0, 0, 13, 255, 246, 0, 10, 255, 236, 255,
    231, 255, 251, 255, 236, 255, 206, 0, 0, 0, 10, 0, 0, 0, 0, 0, 10, 255, 242, 255, 227, 255,
    252, 255, 241, 0, 0, 0, 0, 255, 236, 255, 246, 255, 206, 255, 226, 0, 0, 255, 239, 255, 249,
    255, 226, 255, 236, 255, 241, 255, 246, 0, 0, 255, 246, 255, 226, 255, 236, 0, 0, 0, 0, 255,
    249, 0, 0, 255, 246, 255, 231, 255, 236, 255, 251, 255, 246, 255, 236, 255, 246, 255, 249, 255,
    236, 0, 0, 0, 10, 0, 0, 255, 246, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 255, 246, 0, 4, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 255, 236, 255, 226, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 252, 255, 246, 0, 0, 0, 0, 255, 236, 255, 246, 255,
    196, 0, 0, 0, 0, 255, 246, 0, 0, 255, 236, 255, 246, 255, 246, 0, 0, 0, 0, 255, 251, 255, 246,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 255, 246, 255, 246, 0, 0, 255, 251, 255, 246, 0, 0, 0,
    0, 255, 251, 0, 0, 0, 14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 242, 0, 0, 255, 249,
    0, 0, 0, 0, 255, 242, 0, 0, 255, 236, 0, 4, 0, 9, 0, 0, 0, 0, 255, 226, 255, 222, 255, 246,
    255, 217, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 255, 247, 0, 0, 0, 0, 255, 252, 255, 246, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 255, 246, 255, 226, 255, 247, 255, 226,
    255, 242, 255, 246, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 242, 0, 0, 255, 236, 255, 247,
    255, 251, 255, 251, 255, 252, 0, 0, 255, 252, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 225, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216, 0, 0, 0, 0, 0, 0, 0, 9, 255, 202, 0, 0, 255, 206,
    255, 202, 255, 216, 255, 227, 255, 167, 0, 0, 0, 10, 0, 0, 255, 236, 0, 0, 255, 207, 255, 193,
    255, 247, 255, 236, 0, 0, 0, 0, 255, 241, 255, 236, 255, 176, 255, 196, 255, 236, 255, 207,
    255, 240, 255, 186, 255, 206, 255, 211, 255, 227, 0, 0, 255, 227, 255, 206, 255, 216, 255, 236,
    255, 246, 255, 236, 255, 246, 255, 207, 255, 197, 255, 202, 255, 206, 255, 232, 255, 207, 255,
    206, 255, 226, 255, 202, 255, 236, 0, 0, 0, 0, 255, 226, 255, 187, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    231, 255, 251, 255, 246, 0, 0, 0, 0, 255, 236, 0, 10, 255, 216, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    226, 255, 201, 255, 236, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 255,
    247, 255, 241, 0, 0, 0, 0, 255, 249, 255, 241, 0, 0, 0, 0, 0, 0, 255, 236, 255, 246, 255, 241,
    255, 236, 255, 236, 255, 241, 255, 226, 255, 236, 255, 231, 255, 206, 255, 226, 0, 0, 255, 241,
    255, 241, 255, 241, 255, 234, 255, 241, 255, 231, 255, 236, 255, 236, 255, 241, 255, 246, 255,
    241, 255, 246, 0, 4, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 0, 2, 0, 64, 0, 0, 0,
    218, 0, 218, 0, 63, 0, 2, 0, 29, 0, 10, 0, 10, 0, 3, 0, 11, 0, 11, 0, 1, 0, 12, 0, 13, 0, 2, 0,
    14, 0, 15, 0, 11, 0, 16, 0, 21, 0, 3, 0, 22, 0, 22, 0, 4, 0, 23, 0, 23, 0, 5, 0, 24, 0, 25, 0,
    6, 0, 26, 0, 29, 0, 7, 0, 30, 0, 30, 0, 6, 0, 31, 0, 31, 0, 8, 0, 32, 0, 32, 0, 20, 0, 33, 0,
    34, 0, 9, 0, 35, 0, 35, 0, 10, 0, 36, 0, 37, 0, 6, 0, 38, 0, 46, 0, 11, 0, 47, 0, 47, 0, 12, 0,
    48, 0, 48, 0, 16, 0, 49, 0, 49, 0, 11, 0, 50, 0, 50, 0, 13, 0, 51, 0, 51, 0, 14, 0, 52, 0, 52,
    0, 15, 0, 53, 0, 58, 0, 17, 0, 59, 0, 59, 0, 18, 0, 60, 0, 60, 0, 19, 0, 61, 0, 61, 0, 20, 0,
    62, 0, 63, 0, 21, 0, 64, 0, 64, 0, 22, 0, 218, 0, 218, 0, 14, 0, 1, 0, 2, 0, 246, 0, 23, 0, 23,
    0, 23, 0, 23, 0, 23, 0, 23, 0, 23, 0, 23, 0, 24, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 25, 0, 0, 0, 0,
    0, 0, 0, 35, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, 0,
    1, 0, 0, 0, 26, 0, 2, 0, 3, 0, 3, 0, 3, 0, 3, 0, 3, 0, 3, 0, 4, 0, 27, 0, 28, 0, 5, 0, 5, 0,
    29, 0, 36, 0, 36, 0, 36, 0, 36, 0, 36, 0, 36, 0, 36, 0, 36, 0, 36, 0, 45, 0, 49, 0, 49, 0, 49,
    0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 41, 0, 41, 0, 42, 0, 45, 0, 59, 0, 0, 0,
    58, 0, 58, 0, 58, 0, 58, 0, 59, 0, 58, 0, 46, 0, 0, 0, 45, 0, 47, 0, 45, 0, 48, 0, 48, 0, 48,
    0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 49, 0, 48, 0, 45, 0, 49, 0, 48, 0,
    50, 0, 45, 0, 52, 0, 53, 0, 53, 0, 53, 0, 53, 0, 53, 0, 53, 0, 54, 0, 55, 0, 34, 0, 54, 0, 54,
    0, 54, 0, 56, 0, 41, 0, 41, 0, 41, 0, 41, 0, 41, 0, 41, 0, 41, 0, 41, 0, 0, 0, 0, 0, 0, 0, 57,
    0, 16, 0, 21, 0, 33, 0, 13, 0, 30, 0, 51, 0, 20, 0, 39, 0, 15, 0, 61, 0, 61, 0, 61, 0, 61, 0,
    61, 0, 61, 0, 61, 0, 61, 0, 61, 0, 61, 0, 22, 0, 22, 0, 22, 0, 22, 0, 22, 0, 22, 0, 22, 0, 22,
    0, 22, 0, 22, 0, 22, 0, 22, 0, 22, 0, 0, 0, 22, 0, 22, 0, 22, 0, 17, 0, 17, 0, 11, 0, 11, 0,
    17, 0, 12, 0, 0, 0, 18, 0, 0, 0, 14, 0, 7, 0, 60, 0, 32, 0, 8, 0, 0, 0, 62, 0, 0, 0, 9, 0, 0,
    0, 10, 0, 14, 0, 14, 0, 31, 0, 43, 0, 44, 0, 0, 0, 0, 0, 19, 0, 19, 0, 61, 0, 22, 0, 61, 0, 22,
    0, 0, 0, 49, 0, 0, 0, 26, 0, 0, 0, 64, 0, 14, 0, 0, 0, 40, 0, 14, 0, 40, 0, 40, 0, 40, 0, 0, 0,
    14, 0, 14, 0, 0, 0, 48, 0, 0, 0, 38, 0, 37, 0, 6, 0, 0, 0, 0, 0, 63, 0, 7, 0, 0, 0, 0, 0, 0, 0,
    61, 0, 22, 0, 61, 0, 22, 0, 2, 2, 44, 0, 4, 0, 0, 2, 102, 2, 154, 0, 5, 0, 54, 0, 0, 255, 252,
    255, 241, 255, 216, 255, 226, 255, 236, 255, 216, 255, 241, 255, 236, 255, 226, 255, 246, 255,
    251, 0, 9, 255, 241, 255, 221, 255, 236, 255, 236, 255, 226, 255, 246, 255, 232, 255, 236, 255,
    249, 255, 249, 255, 244, 255, 236, 255, 247, 255, 254, 255, 231, 255, 251, 0, 4, 255, 246, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 255, 206, 0, 0, 255, 246, 0, 0, 255, 244, 255, 206, 0,
    0, 255, 216, 255, 246, 0, 0, 255, 236, 0, 0, 0, 0, 255, 236, 255, 236, 255, 236, 255, 251, 0,
    0, 0, 0, 255, 251, 0, 0, 255, 251, 255, 251, 255, 236, 255, 246, 255, 251, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 255, 236, 0, 0, 0, 10, 0, 10, 0, 0, 0, 10, 255, 246, 0, 10, 0, 0, 0, 0, 0, 0, 0, 43, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 9, 255, 156, 0, 10, 0, 0, 0, 0, 255, 156, 0, 0, 0, 0, 0,
    10, 255, 246, 255, 206, 0, 0, 255, 241, 0, 0, 255, 156, 0, 0, 255, 226, 255, 196, 255, 246,
    255, 236, 0, 10, 0, 10, 255, 241, 255, 216, 255, 236, 255, 226, 255, 246, 255, 156, 255, 246,
    255, 226, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 246, 0, 0, 0, 0, 255, 246, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 231, 255, 236, 255, 252, 255, 251, 0, 0, 255, 246, 0, 0, 0, 0,
    255, 236, 0, 10, 255, 251, 255, 231, 0, 1, 0, 27, 0, 73, 0, 74, 0, 78, 0, 79, 0, 80, 0, 81, 0,
    82, 0, 83, 0, 84, 0, 97, 0, 105, 0, 106, 0, 107, 0, 108, 0, 109, 0, 110, 0, 111, 0, 112, 0,
    113, 0, 114, 0, 115, 0, 133, 0, 136, 0, 139, 0, 150, 0, 209, 0, 210, 0, 2, 0, 8, 0, 73, 0, 74,
    0, 2, 0, 78, 0, 84, 0, 2, 0, 97, 0, 97, 0, 1, 0, 105, 0, 115, 0, 2, 0, 133, 0, 133, 0, 4, 0,
    136, 0, 136, 0, 1, 0, 139, 0, 139, 0, 1, 0, 209, 0, 210, 0, 3, 0, 2, 0, 74, 0, 2, 0, 9, 0, 35,
    0, 10, 0, 10, 0, 36, 0, 31, 0, 31, 0, 1, 0, 51, 0, 51, 0, 2, 0, 52, 0, 52, 0, 3, 0, 59, 0, 59,
    0, 4, 0, 60, 0, 60, 0, 5, 0, 62, 0, 63, 0, 6, 0, 64, 0, 64, 0, 7, 0, 65, 0, 73, 0, 31, 0, 75,
    0, 84, 0, 45, 0, 87, 0, 87, 0, 52, 0, 91, 0, 94, 0, 12, 0, 96, 0, 96, 0, 12, 0, 105, 0, 113, 0,
    45, 0, 116, 0, 116, 0, 45, 0, 118, 0, 118, 0, 18, 0, 120, 0, 120, 0, 21, 0, 127, 0, 127, 0, 25,
    0, 128, 0, 128, 0, 26, 0, 129, 0, 129, 0, 34, 0, 130, 0, 132, 0, 25, 0, 133, 0, 133, 0, 28, 0,
    145, 0, 145, 0, 49, 0, 146, 0, 146, 0, 14, 0, 147, 0, 147, 0, 23, 0, 148, 0, 148, 0, 22, 0,
    149, 0, 149, 0, 42, 0, 150, 0, 150, 0, 11, 0, 151, 0, 151, 0, 47, 0, 152, 0, 152, 0, 19, 0,
    153, 0, 153, 0, 41, 0, 154, 0, 154, 0, 13, 0, 155, 0, 164, 0, 29, 0, 165, 0, 177, 0, 30, 0,
    179, 0, 181, 0, 30, 0, 182, 0, 183, 0, 33, 0, 184, 0, 185, 0, 51, 0, 186, 0, 186, 0, 33, 0,
    189, 0, 189, 0, 16, 0, 190, 0, 190, 0, 46, 0, 191, 0, 191, 0, 53, 0, 192, 0, 192, 0, 8, 0, 193,
    0, 193, 0, 44, 0, 194, 0, 194, 0, 20, 0, 195, 0, 195, 0, 9, 0, 199, 0, 199, 0, 39, 0, 201, 0,
    201, 0, 40, 0, 202, 0, 203, 0, 53, 0, 204, 0, 204, 0, 24, 0, 205, 0, 205, 0, 43, 0, 206, 0,
    206, 0, 32, 0, 209, 0, 210, 0, 17, 0, 211, 0, 211, 0, 29, 0, 212, 0, 212, 0, 30, 0, 213, 0,
    213, 0, 29, 0, 214, 0, 214, 0, 30, 0, 216, 0, 216, 0, 45, 0, 218, 0, 218, 0, 2, 0, 219, 0, 219,
    0, 48, 0, 220, 0, 220, 0, 27, 0, 221, 0, 221, 0, 53, 0, 224, 0, 224, 0, 53, 0, 229, 0, 230, 0,
    53, 0, 233, 0, 233, 0, 15, 0, 234, 0, 234, 0, 38, 0, 235, 0, 235, 0, 50, 0, 236, 0, 236, 0, 37,
    0, 240, 0, 240, 0, 8, 0, 241, 0, 241, 0, 10, 0, 244, 0, 244, 0, 29, 0, 245, 0, 245, 0, 30, 0,
    246, 0, 246, 0, 29, 0, 247, 0, 247, 0, 30, 0, 2, 7, 204, 0, 4, 0, 0, 8, 18, 8, 202, 0, 18, 0,
    55, 0, 0, 255, 241, 0, 0, 255, 241, 255, 216, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 246, 255, 251, 0, 0, 0, 0, 255, 206, 0, 0, 255, 226, 255, 246, 255, 226, 0, 0, 0, 0, 0, 0,
    255, 251, 0, 0, 0, 0, 255, 241, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 255, 241, 255, 241, 0, 0, 255, 226, 0, 0, 255, 246, 255, 236, 0, 0, 255, 226, 255, 246,
    255, 226, 0, 0, 255, 213, 0, 0, 0, 0, 255, 241, 255, 243, 0, 10, 255, 221, 0, 0, 255, 226, 0,
    0, 0, 0, 255, 246, 0, 0, 0, 0, 255, 246, 0, 10, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    236, 0, 4, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0,
    50, 0, 9, 0, 30, 0, 5, 0, 0, 0, 0, 255, 243, 0, 0, 255, 236, 0, 0, 255, 236, 0, 0, 0, 20, 255,
    246, 0, 20, 255, 206, 0, 50, 0, 70, 0, 60, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 30, 255, 246,
    0, 36, 0, 36, 255, 232, 0, 20, 255, 226, 255, 241, 0, 6, 0, 0, 255, 246, 255, 246, 0, 20, 0, 0,
    255, 251, 0, 24, 0, 0, 0, 60, 0, 48, 0, 80, 0, 4, 0, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 241, 0, 0, 255, 246, 0, 0, 255, 246, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216, 255,
    226, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 231, 0, 0, 255,
    206, 0, 0, 255, 226, 255, 221, 255, 226, 0, 0, 0, 0, 0, 0, 255, 244, 255, 254, 0, 0, 255, 236,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 33, 0, 23, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 13, 0, 27, 0, 23, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    13, 0, 0, 0, 47, 0, 47, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 14, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 37, 0, 47, 0, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0, 14, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    246, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 246, 0, 0, 0, 0, 255,
    251, 255, 232, 0, 4, 255, 241, 255, 241, 255, 242, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 255,
    241, 255, 251, 0, 4, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 221, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 0,
    0, 255, 226, 255, 246, 255, 236, 0, 0, 0, 0, 0, 0, 255, 249, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216, 0, 0, 0, 0, 0, 0, 0, 0, 255, 231, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 255, 216, 0, 0, 0, 19, 255, 206, 0, 0, 255, 246, 0, 0, 0, 0, 255, 226, 255, 241,
    255, 226, 255, 246, 255, 223, 0, 0, 0, 0, 255, 236, 0, 10, 255, 176, 255, 226, 0, 4, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 20, 255, 236, 0, 0, 0, 0, 255, 196, 255, 251, 255, 176,
    255, 241, 0, 10, 0, 0, 255, 246, 255, 226, 255, 246, 0, 0, 255, 241, 255, 236, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 246, 0, 0, 255, 226, 0, 0, 255,
    226, 255, 241, 255, 231, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0,
    0, 255, 246, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 255, 246, 0, 0, 255, 251,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216,
    0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 255, 246, 255, 236, 0, 0, 255, 216, 0, 0, 255, 251, 255, 241,
    255, 236, 0, 4, 255, 226, 255, 241, 255, 236, 255, 246, 0, 0, 0, 0, 255, 251, 0, 0, 255, 246,
    0, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 255, 246, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 255, 231, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    236, 0, 0, 255, 236, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 242, 0, 0, 0, 9, 255, 236, 0, 0, 0, 0,
    0, 0, 0, 0, 255, 246, 255, 254, 255, 246, 0, 0, 255, 246, 0, 0, 0, 0, 255, 252, 0, 0, 255, 216,
    255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 255, 251, 0, 0, 0, 0, 0, 0,
    255, 246, 255, 226, 0, 0, 0, 4, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 255, 249, 255, 242, 0, 0, 0,
    0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 255, 236, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 255,
    236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    236, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 4, 255, 236, 0, 0, 0, 0, 255, 241, 0,
    0, 255, 241, 255, 251, 255, 236, 0, 0, 255, 221, 0, 0, 255, 246, 255, 251, 255, 241, 0, 4, 255,
    231, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 255, 252, 0, 4, 255, 251, 0, 9, 0, 9, 0, 0,
    0, 0, 0, 0, 255, 246, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 0, 0, 0, 0, 0, 0, 0, 4, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 11, 0, 65, 0, 72, 0, 0, 0, 75, 0, 77, 0,
    8, 0, 85, 0, 89, 0, 11, 0, 91, 0, 96, 0, 16, 0, 99, 0, 104, 0, 22, 0, 116, 0, 132, 0, 28, 0,
    134, 0, 135, 0, 45, 0, 137, 0, 138, 0, 47, 0, 140, 0, 141, 0, 49, 0, 216, 0, 216, 0, 51, 0,
    232, 0, 232, 0, 52, 0, 2, 0, 30, 0, 75, 0, 76, 0, 1, 0, 77, 0, 77, 0, 2, 0, 85, 0, 86, 0, 3, 0,
    87, 0, 87, 0, 4, 0, 88, 0, 88, 0, 9, 0, 89, 0, 89, 0, 6, 0, 91, 0, 94, 0, 7, 0, 95, 0, 95, 0,
    6, 0, 96, 0, 96, 0, 7, 0, 99, 0, 99, 0, 17, 0, 100, 0, 101, 0, 8, 0, 102, 0, 104, 0, 9, 0, 116,
    0, 116, 0, 10, 0, 117, 0, 117, 0, 11, 0, 118, 0, 118, 0, 12, 0, 119, 0, 119, 0, 5, 0, 120, 0,
    120, 0, 13, 0, 121, 0, 126, 0, 14, 0, 127, 0, 127, 0, 15, 0, 128, 0, 128, 0, 16, 0, 129, 0,
    129, 0, 17, 0, 130, 0, 132, 0, 15, 0, 134, 0, 134, 0, 3, 0, 135, 0, 135, 0, 14, 0, 137, 0, 137,
    0, 8, 0, 138, 0, 138, 0, 3, 0, 140, 0, 140, 0, 14, 0, 141, 0, 141, 0, 8, 0, 216, 0, 216, 0, 1,
    0, 232, 0, 232, 0, 14, 0, 1, 0, 62, 0, 186, 0, 54, 0, 54, 0, 0, 0, 29, 0, 29, 0, 29, 0, 29, 0,
    29, 0, 29, 0, 29, 0, 29, 0, 29, 0, 49, 0, 16, 0, 16, 0, 16, 0, 16, 0, 16, 0, 16, 0, 16, 0, 16,
    0, 16, 0, 16, 0, 8, 0, 8, 0, 10, 0, 49, 0, 53, 0, 0, 0, 45, 0, 45, 0, 45, 0, 45, 0, 53, 0, 45,
    0, 41, 0, 0, 0, 49, 0, 14, 0, 49, 0, 52, 0, 52, 0, 52, 0, 16, 0, 16, 0, 16, 0, 16, 0, 16, 0,
    16, 0, 16, 0, 16, 0, 16, 0, 52, 0, 49, 0, 16, 0, 52, 0, 42, 0, 49, 0, 23, 0, 24, 0, 24, 0, 24,
    0, 24, 0, 24, 0, 24, 0, 25, 0, 26, 0, 44, 0, 25, 0, 25, 0, 25, 0, 38, 0, 8, 0, 8, 0, 8, 0, 8,
    0, 8, 0, 8, 0, 8, 0, 8, 0, 0, 0, 0, 0, 0, 0, 27, 0, 17, 0, 33, 0, 43, 0, 9, 0, 40, 0, 22, 0,
    21, 0, 6, 0, 15, 0, 39, 0, 39, 0, 39, 0, 39, 0, 39, 0, 39, 0, 39, 0, 39, 0, 39, 0, 39, 0, 28,
    0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 28, 0, 0, 0,
    28, 0, 28, 0, 28, 0, 18, 0, 18, 0, 36, 0, 36, 0, 18, 0, 46, 0, 0, 0, 19, 0, 0, 0, 13, 0, 3, 0,
    51, 0, 32, 0, 4, 0, 0, 0, 47, 0, 0, 0, 30, 0, 0, 0, 31, 0, 13, 0, 13, 0, 34, 0, 11, 0, 12, 0,
    0, 0, 0, 0, 20, 0, 20, 0, 39, 0, 28, 0, 39, 0, 28, 0, 0, 0, 16, 0, 0, 0, 0, 0, 0, 0, 37, 0, 13,
    0, 0, 0, 7, 0, 13, 0, 7, 0, 7, 0, 7, 0, 0, 0, 13, 0, 13, 0, 0, 0, 52, 0, 50, 0, 35, 0, 1, 0, 2,
    0, 0, 0, 0, 0, 5, 0, 3, 0, 0, 0, 48, 0, 48, 0, 39, 0, 28, 0, 39, 0, 28, 0, 2, 1, 128, 0, 4, 0,
    0, 1, 154, 1, 206, 0, 8, 0, 23, 0, 0, 255, 250, 255, 177, 255, 217, 255, 242, 255, 187, 255,
    246, 255, 241, 255, 236, 255, 236, 255, 176, 255, 236, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 247, 255, 196, 255, 246, 0, 0, 255, 216, 255, 206,
    255, 226, 0, 10, 0, 0, 0, 10, 0, 0, 0, 0, 255, 216, 255, 206, 255, 226, 255, 246, 0, 10, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 206, 255, 241, 255, 246, 255, 211, 255, 236, 0, 0, 0,
    0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 255, 236, 255, 226, 0, 0, 0, 0, 255, 246, 255, 246, 255,
    246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 176, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 250, 0, 0, 0, 0, 0,
    0, 0, 0, 255, 231, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0,
    255, 241, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    196, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 241, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
    246, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 255, 236,
    0, 1, 0, 11, 0, 219, 0, 220, 0, 223, 0, 225, 0, 226, 0, 227, 0, 233, 0, 234, 0, 235, 0, 236, 0,
    241, 0, 1, 0, 219, 0, 23, 0, 6, 0, 7, 0, 0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 4, 0, 4, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 5, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 2, 0, 31, 0, 2, 0, 9,
    0, 13, 0, 10, 0, 10, 0, 14, 0, 12, 0, 13, 0, 22, 0, 23, 0, 23, 0, 22, 0, 31, 0, 31, 0, 1, 0,
    38, 0, 46, 0, 22, 0, 49, 0, 49, 0, 22, 0, 51, 0, 51, 0, 21, 0, 52, 0, 52, 0, 2, 0, 59, 0, 59,
    0, 3, 0, 60, 0, 60, 0, 4, 0, 61, 0, 61, 0, 15, 0, 62, 0, 63, 0, 5, 0, 64, 0, 64, 0, 6, 0, 65,
    0, 73, 0, 7, 0, 75, 0, 84, 0, 16, 0, 85, 0, 86, 0, 8, 0, 105, 0, 113, 0, 16, 0, 116, 0, 116, 0,
    16, 0, 118, 0, 118, 0, 18, 0, 120, 0, 120, 0, 17, 0, 127, 0, 127, 0, 11, 0, 128, 0, 128, 0, 12,
    0, 129, 0, 129, 0, 19, 0, 130, 0, 132, 0, 11, 0, 133, 0, 133, 0, 20, 0, 134, 0, 141, 0, 8, 0,
    150, 0, 150, 0, 9, 0, 209, 0, 210, 0, 10, 0, 216, 0, 216, 0, 16, 0, 218, 0, 218, 0, 21, 0, 2,
    7, 240, 0, 4, 0, 0, 8, 42, 8, 172, 0, 18, 0, 56, 0, 0, 255, 226, 255, 206, 0, 4, 0, 4, 0, 4,
    255, 236, 0, 9, 0, 33, 255, 246, 255, 156, 0, 10, 0, 9, 0, 9, 0, 9, 0, 4, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 206, 255, 226, 0, 0, 255, 236, 255, 226, 0,
    0, 0, 0, 0, 0, 255, 156, 255, 236, 0, 0, 0, 0, 0, 0, 255, 196, 255, 236, 255, 196, 0, 20, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 9, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 47, 0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 27, 0,
    37, 0, 9, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 13, 0, 4, 0, 13, 0, 4, 0, 0, 0, 0, 0, 47, 0, 0, 0, 0, 0,
    10, 0, 0, 0, 0, 0, 0, 0, 9, 0, 9, 0, 0, 0, 0, 0, 32, 0, 37, 0, 9, 0, 9, 0, 4, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0,
    20, 255, 216, 255, 246, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 4, 0, 4, 0, 4, 255,
    202, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 4, 255, 206, 0, 4, 255, 251, 255,
    216, 255, 227, 0, 10, 255, 231, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216, 0, 0, 0, 0, 0, 27, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 255, 236, 0, 0, 0, 0, 255, 241, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 236, 255, 236, 255, 206, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 216, 255,
    236, 0, 0, 255, 241, 255, 246, 0, 0, 0, 0, 255, 216, 255, 236, 0, 0, 255, 246, 255, 251, 255,
    236, 255, 216, 255, 216, 0, 0, 0, 0, 0, 0, 255, 241, 0, 0, 0, 0, 255, 236, 255, 236, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 255,
    226, 255, 206, 255, 231, 0, 0, 255, 241, 255, 241, 0, 0, 0, 0, 255, 206, 0, 0, 255, 251, 255,
    246, 0, 0, 255, 221, 255, 202, 255, 226, 0, 0, 0, 0, 0, 0, 255, 247, 255, 222, 0, 0, 255, 216,
    255, 246, 255, 226, 255, 196, 0, 0, 255, 246, 255, 186, 255, 196, 0, 0, 255, 196, 255, 196,
    255, 226, 255, 206, 255, 246, 255, 236, 255, 176, 255, 196, 255, 195, 255, 176, 255, 236, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0,
    0, 0, 0, 0, 255, 241, 0, 0, 0, 10, 255, 251, 255, 216, 0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0,
    255, 241, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 251, 255,
    246, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 47, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 36, 0,
    43, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 9, 255, 196, 255, 206, 255, 226, 0, 0, 255, 242, 0, 0,
    255, 246, 0, 0, 255, 156, 255, 226, 255, 216, 255, 236, 0, 4, 255, 167, 0, 4, 255, 206, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 10, 0, 4, 255, 116, 0, 4, 255, 223, 255, 156, 255, 206, 0, 4,
    0, 0, 0, 9, 255, 241, 0, 0, 255, 231, 255, 156, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 0, 0, 255,
    246, 255, 236, 255, 246, 255, 156, 255, 176, 255, 246, 255, 216, 255, 246, 255, 244, 255, 206,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 156, 0, 0, 0, 0, 0, 9,
    0, 0, 0, 0, 0, 0, 0, 0, 255, 206, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 236, 255, 236,
    255, 176, 255, 216, 255, 226, 255, 232, 255, 236, 0, 0, 255, 216, 255, 196, 255, 206, 255, 226,
    255, 216, 255, 236, 0, 0, 255, 167, 255, 241, 255, 196, 0, 13, 0, 0, 0, 0, 255, 236, 255, 226,
    255, 226, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 255, 236, 255, 246, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 255, 216, 0, 0, 0, 0, 0, 0, 255, 206, 255, 226, 0, 0, 255,
    206, 255, 116, 0, 0, 255, 226, 255, 236, 255, 236, 255, 226, 0, 0, 255, 236, 255, 196, 0, 0, 0,
    9, 0, 0, 255, 236, 255, 206, 0, 0, 255, 236, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 226, 255, 226, 255, 236,
    0, 0, 0, 0, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 206, 255, 206,
    255, 196, 255, 236, 255, 236, 0, 0, 255, 236, 0, 0, 255, 156, 255, 236, 255, 226, 255, 236, 0,
    0, 255, 176, 0, 0, 255, 176, 0, 36, 0, 0, 0, 24, 0, 0, 0, 0, 255, 236, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    255, 236, 255, 216, 255, 226, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 255, 246, 0, 2, 0, 9,
    0, 182, 0, 196, 0, 0, 0, 198, 0, 198, 0, 15, 0, 200, 0, 200, 0, 16, 0, 202, 0, 206, 0, 17, 0,
    221, 0, 221, 0, 22, 0, 224, 0, 224, 0, 23, 0, 229, 0, 229, 0, 24, 0, 240, 0, 240, 0, 25, 0,
    242, 0, 243, 0, 26, 0, 1, 0, 182, 0, 62, 0, 13, 0, 13, 0, 5, 0, 5, 0, 13, 0, 6, 0, 7, 0, 14, 0,
    15, 0, 10, 0, 0, 0, 11, 0, 16, 0, 1, 0, 12, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0, 10, 0, 10, 0, 17,
    0, 8, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 10, 0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 0, 2, 0, 79, 0, 2, 0, 9, 0, 1, 0, 10, 0, 10, 0, 2,
    0, 12, 0, 13, 0, 46, 0, 23, 0, 23, 0, 46, 0, 26, 0, 29, 0, 20, 0, 31, 0, 31, 0, 21, 0, 38, 0,
    46, 0, 46, 0, 49, 0, 49, 0, 46, 0, 51, 0, 51, 0, 24, 0, 52, 0, 52, 0, 3, 0, 53, 0, 58, 0, 47,
    0, 59, 0, 59, 0, 4, 0, 60, 0, 60, 0, 5, 0, 61, 0, 61, 0, 22, 0, 62, 0, 63, 0, 16, 0, 64, 0, 64,
    0, 17, 0, 65, 0, 73, 0, 6, 0, 75, 0, 84, 0, 9, 0, 85, 0, 86, 0, 7, 0, 87, 0, 87, 0, 50, 0, 91,
    0, 94, 0, 8, 0, 96, 0, 96, 0, 8, 0, 97, 0, 97, 0, 19, 0, 100, 0, 100, 0, 55, 0, 102, 0, 104, 0,
    44, 0, 105, 0, 113, 0, 9, 0, 114, 0, 114, 0, 44, 0, 116, 0, 116, 0, 9, 0, 117, 0, 117, 0, 44,
    0, 118, 0, 118, 0, 32, 0, 120, 0, 120, 0, 12, 0, 121, 0, 126, 0, 45, 0, 127, 0, 127, 0, 13, 0,
    128, 0, 128, 0, 14, 0, 129, 0, 129, 0, 15, 0, 130, 0, 132, 0, 13, 0, 133, 0, 133, 0, 26, 0,
    134, 0, 141, 0, 7, 0, 145, 0, 145, 0, 53, 0, 146, 0, 146, 0, 30, 0, 147, 0, 147, 0, 41, 0, 148,
    0, 148, 0, 34, 0, 149, 0, 149, 0, 29, 0, 150, 0, 150, 0, 25, 0, 151, 0, 151, 0, 52, 0, 152, 0,
    152, 0, 33, 0, 154, 0, 154, 0, 37, 0, 165, 0, 177, 0, 54, 0, 179, 0, 181, 0, 54, 0, 182, 0,
    183, 0, 10, 0, 184, 0, 185, 0, 23, 0, 186, 0, 186, 0, 10, 0, 189, 0, 189, 0, 31, 0, 190, 0,
    190, 0, 39, 0, 191, 0, 191, 0, 18, 0, 192, 0, 192, 0, 48, 0, 194, 0, 194, 0, 40, 0, 195, 0,
    195, 0, 27, 0, 201, 0, 201, 0, 28, 0, 202, 0, 203, 0, 18, 0, 204, 0, 204, 0, 42, 0, 205, 0,
    205, 0, 51, 0, 206, 0, 206, 0, 36, 0, 209, 0, 210, 0, 11, 0, 212, 0, 212, 0, 54, 0, 214, 0,
    214, 0, 54, 0, 216, 0, 216, 0, 9, 0, 218, 0, 218, 0, 24, 0, 220, 0, 220, 0, 43, 0, 221, 0, 221,
    0, 18, 0, 224, 0, 224, 0, 18, 0, 229, 0, 230, 0, 18, 0, 232, 0, 232, 0, 44, 0, 233, 0, 233, 0,
    38, 0, 235, 0, 235, 0, 35, 0, 239, 0, 239, 0, 49, 0, 240, 0, 240, 0, 48, 0, 245, 0, 245, 0, 54,
    0, 247, 0, 247, 0, 54, 0, 2, 0, 72, 0, 4, 0, 0, 0, 90, 0, 130, 0, 7, 0, 4, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 10, 255, 241, 255, 176, 0, 0, 255, 241, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 255, 176,
    0, 0, 255, 146, 255, 166, 255, 56, 0, 0, 0, 0, 255, 226, 0, 0, 0, 0, 0, 0, 255, 236, 255, 236,
    0, 1, 0, 7, 0, 219, 0, 220, 0, 234, 0, 235, 0, 236, 0, 239, 0, 241, 0, 2, 0, 6, 0, 219, 0, 219,
    0, 5, 0, 220, 0, 220, 0, 6, 0, 234, 0, 234, 0, 2, 0, 236, 0, 236, 0, 1, 0, 239, 0, 239, 0, 3,
    0, 241, 0, 241, 0, 4, 0, 2, 0, 8, 0, 182, 0, 183, 0, 3, 0, 184, 0, 185, 0, 1, 0, 186, 0, 186,
    0, 3, 0, 191, 0, 191, 0, 2, 0, 202, 0, 203, 0, 2, 0, 221, 0, 221, 0, 2, 0, 224, 0, 224, 0, 2,
    0, 229, 0, 230, 0, 2, 0, 1, 0, 0, 0, 10, 1, 22, 1, 202, 0, 4, 68, 70, 76, 84, 0, 26, 99, 121,
    114, 108, 0, 26, 103, 114, 101, 107, 0, 26, 108, 97, 116, 110, 0, 30, 0, 190, 0, 0, 0, 70, 0,
    11, 65, 70, 75, 32, 0, 186, 65, 90, 69, 32, 0, 88, 67, 65, 84, 32, 0, 106, 67, 82, 84, 32, 0,
    124, 72, 85, 78, 32, 0, 142, 75, 65, 90, 32, 0, 150, 77, 79, 76, 32, 0, 186, 80, 76, 75, 32, 0,
    168, 82, 79, 77, 32, 0, 186, 84, 65, 84, 32, 0, 202, 84, 82, 75, 32, 0, 220, 0, 0, 255, 255, 0,
    6, 0, 0, 0, 1, 0, 2, 0, 3, 0, 4, 0, 13, 0, 0, 255, 255, 0, 6, 0, 0, 0, 2, 0, 3, 0, 4, 0, 5, 0,
    13, 0, 0, 255, 255, 0, 6, 0, 0, 0, 2, 0, 3, 0, 4, 0, 6, 0, 13, 0, 0, 255, 255, 0, 6, 0, 0, 0,
    2, 0, 3, 0, 4, 0, 7, 0, 13, 0, 0, 255, 255, 0, 1, 0, 8, 0, 0, 255, 255, 0, 6, 0, 0, 0, 2, 0, 3,
    0, 4, 0, 9, 0, 13, 0, 0, 255, 255, 0, 6, 0, 0, 0, 2, 0, 3, 0, 4, 0, 10, 0, 13, 0, 0, 255, 255,
    0, 5, 0, 0, 0, 2, 0, 3, 0, 4, 0, 13, 0, 0, 255, 255, 0, 6, 0, 0, 0, 2, 0, 3, 0, 4, 0, 11, 0,
    13, 0, 0, 255, 255, 0, 6, 0, 0, 0, 2, 0, 3, 0, 4, 0, 12, 0, 13, 0, 14, 99, 97, 108, 116, 0, 86,
    99, 99, 109, 112, 0, 96, 100, 110, 111, 109, 0, 104, 102, 114, 97, 99, 0, 110, 108, 105, 103,
    97, 0, 120, 108, 111, 99, 108, 0, 126, 108, 111, 99, 108, 0, 132, 108, 111, 99, 108, 0, 138,
    108, 111, 99, 108, 0, 144, 108, 111, 99, 108, 0, 150, 108, 111, 99, 108, 0, 156, 108, 111, 99,
    108, 0, 162, 108, 111, 99, 108, 0, 168, 110, 117, 109, 114, 0, 174, 0, 0, 0, 3, 0, 16, 0, 17,
    0, 18, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 11, 0, 0, 0, 3, 0, 12, 0, 13, 0, 14, 0, 0, 0, 1,
    0, 15, 0, 0, 0, 1, 0, 3, 0, 0, 0, 1, 0, 7, 0, 0, 0, 1, 0, 4, 0, 0, 0, 1, 0, 5, 0, 0, 0, 1, 0,
    8, 0, 0, 0, 1, 0, 9, 0, 0, 0, 1, 0, 6, 0, 0, 0, 1, 0, 2, 0, 0, 0, 1, 0, 10, 0, 22, 0, 46, 0,
    92, 1, 26, 1, 26, 1, 26, 0, 152, 1, 26, 0, 214, 1, 26, 1, 46, 1, 76, 1, 118, 1, 188, 1, 208, 1,
    232, 2, 48, 2, 134, 2, 188, 2, 220, 3, 52, 3, 80, 3, 126, 0, 6, 0, 0, 0, 2, 0, 10, 0, 28, 0, 3,
    0, 1, 3, 10, 0, 1, 3, 10, 0, 0, 0, 1, 0, 0, 0, 19, 0, 3, 0, 1, 2, 174, 0, 1, 2, 248, 0, 0, 0,
    1, 0, 0, 0, 19, 0, 6, 0, 0, 0, 2, 0, 10, 0, 28, 0, 3, 0, 0, 0, 1, 2, 220, 0, 1, 0, 36, 0, 1, 0,
    0, 0, 19, 0, 3, 0, 1, 0, 18, 0, 1, 2, 202, 0, 0, 0, 1, 0, 0, 0, 19, 0, 1, 0, 5, 1, 12, 1, 17,
    1, 19, 1, 21, 1, 23, 0, 1, 0, 0, 0, 1, 0, 8, 0, 2, 0, 28, 0, 11, 0, 4, 0, 18, 0, 27, 0, 40, 0,
    55, 0, 67, 0, 81, 0, 92, 0, 107, 0, 123, 1, 14, 0, 1, 0, 11, 0, 3, 0, 17, 0, 26, 0, 39, 0, 54,
    0, 66, 0, 80, 0, 91, 0, 106, 0, 122, 1, 11, 0, 6, 0, 0, 0, 2, 0, 10, 0, 36, 0, 3, 0, 0, 0, 2,
    0, 20, 0, 46, 0, 1, 0, 20, 0, 1, 0, 0, 0, 20, 0, 1, 0, 1, 0, 100, 0, 3, 0, 0, 0, 2, 0, 26, 0,
    20, 0, 1, 0, 26, 0, 1, 0, 0, 0, 20, 0, 1, 0, 1, 0, 191, 0, 1, 0, 1, 0, 33, 0, 1, 0, 0, 0, 1, 0,
    8, 0, 1, 0, 6, 0, 6, 0, 1, 0, 1, 0, 89, 0, 1, 0, 0, 0, 1, 0, 8, 0, 2, 0, 12, 0, 3, 0, 41, 0,
    108, 1, 15, 0, 1, 0, 3, 0, 39, 0, 106, 1, 11, 0, 1, 0, 0, 0, 1, 0, 8, 0, 2, 0, 76, 0, 14, 0,
    165, 0, 166, 0, 167, 0, 168, 0, 169, 0, 170, 0, 171, 0, 172, 0, 173, 0, 174, 0, 212, 0, 214, 0,
    245, 0, 247, 0, 1, 0, 0, 0, 1, 0, 8, 0, 2, 0, 34, 0, 14, 0, 155, 0, 156, 0, 157, 0, 158, 0,
    159, 0, 160, 0, 161, 0, 162, 0, 163, 0, 164, 0, 211, 0, 213, 0, 244, 0, 246, 0, 2, 0, 4, 0,
    145, 0, 154, 0, 0, 0, 196, 0, 197, 0, 10, 0, 221, 0, 221, 0, 12, 0, 225, 0, 225, 0, 13, 0, 1,
    0, 0, 0, 1, 0, 8, 0, 1, 0, 6, 255, 240, 0, 1, 0, 1, 0, 194, 0, 1, 0, 0, 0, 1, 0, 8, 0, 1, 0, 6,
    0, 20, 0, 2, 0, 1, 0, 145, 0, 154, 0, 0, 0, 6, 0, 0, 0, 2, 0, 10, 0, 34, 0, 3, 0, 1, 0, 18, 0,
    1, 0, 52, 0, 0, 0, 1, 0, 0, 0, 21, 0, 1, 0, 1, 0, 178, 0, 3, 0, 1, 0, 18, 0, 1, 0, 28, 0, 0, 0,
    1, 0, 0, 0, 21, 0, 2, 0, 1, 0, 155, 0, 164, 0, 0, 0, 2, 0, 1, 0, 165, 0, 174, 0, 0, 0, 4, 0, 0,
    0, 1, 0, 8, 0, 1, 0, 72, 0, 1, 0, 8, 0, 7, 0, 16, 0, 24, 0, 32, 0, 40, 0, 46, 0, 52, 0, 58, 0,
    135, 0, 3, 0, 85, 0, 89, 0, 136, 0, 3, 0, 85, 0, 97, 0, 137, 0, 3, 0, 85, 0, 100, 0, 134, 0, 2,
    0, 85, 0, 140, 0, 2, 0, 89, 0, 139, 0, 2, 0, 97, 0, 141, 0, 2, 0, 100, 0, 1, 0, 1, 0, 85, 0, 6,
    0, 0, 0, 1, 0, 8, 0, 3, 0, 0, 0, 1, 0, 18, 0, 1, 0, 26, 0, 1, 0, 0, 0, 21, 0, 1, 0, 2, 0, 85,
    0, 134, 0, 1, 0, 8, 0, 74, 0, 88, 0, 99, 0, 100, 0, 101, 0, 115, 0, 119, 0, 120, 0, 4, 0, 0, 0,
    1, 0, 8, 0, 1, 0, 18, 0, 1, 0, 8, 0, 1, 0, 4, 0, 236, 0, 2, 0, 235, 0, 1, 0, 1, 0, 193, 0, 6,
    0, 0, 0, 2, 0, 10, 0, 38, 0, 3, 0, 1, 0, 18, 0, 1, 0, 62, 0, 0, 0, 1, 0, 0, 0, 21, 0, 2, 0, 1,
    0, 2, 0, 64, 0, 0, 0, 3, 0, 1, 0, 18, 0, 1, 0, 34, 0, 0, 0, 1, 0, 0, 0, 21, 0, 1, 0, 6, 1, 12,
    1, 13, 1, 17, 1, 19, 1, 21, 1, 23, 0, 1, 0, 6, 1, 11, 1, 15, 1, 16, 1, 18, 1, 20, 1, 22, 0, 1,
    0, 0, 0, 1, 0, 8, 0, 1, 0, 6, 0, 1, 0, 1, 0, 5, 1, 11, 1, 16, 1, 18, 1, 20, 1, 22, 0, 4, 0, 0,
    0, 1, 0, 8, 0, 1, 0, 30, 0, 2, 0, 10, 0, 20, 0, 1, 0, 4, 0, 34, 0, 2, 0, 191, 0, 1, 0, 4, 0,
    101, 0, 2, 0, 191, 0, 1, 0, 2, 0, 33, 0, 100, 0, 1, 0, 0, 0, 1, 0, 8, 0, 2, 0, 50, 0, 22, 0,
    142, 0, 143, 0, 142, 0, 86, 0, 143, 0, 138, 0, 155, 0, 156, 0, 157, 0, 158, 0, 159, 0, 160, 0,
    161, 0, 162, 0, 163, 0, 164, 1, 12, 1, 13, 1, 17, 1, 19, 1, 21, 1, 23, 0, 1, 0, 22, 0, 2, 0,
    38, 0, 65, 0, 85, 0, 105, 0, 134, 0, 165, 0, 166, 0, 167, 0, 168, 0, 169, 0, 170, 0, 171, 0,
    172, 0, 173, 0, 174, 1, 11, 1, 15, 1, 16, 1, 18, 1, 20, 1, 22, 0, 0,
];

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::menu::Highlight;
    // ------------------------------------------------------------------- fusão entre temas

    /// Menu parado de `theme` (8 itens, escala 1), com `highlights`, no quadro do layout.
    fn still_level(theme: &str, back: Option<bool>, highlights: &[Highlight]) -> tiny_skia::Pixmap {
        let mut skin = Skin::new(builtin_catalog().resolve(theme).expect("tema pronto"));
        skin.set_highlights(highlights);
        let l = layout(8, 1.0);
        let side = (l.center.0 * 2.0).ceil() as u32;
        let mut p = tiny_skia::Pixmap::new(side, side).expect("pixmap");
        let labels = ["a", "b", "c", "d", "e", "f", "g", "h"];
        skin.render_menu_frame(
            &mut p.as_mut(),
            &l,
            &labels,
            &[None; 8],
            None,
            back,
            MenuFrame {
                since_open_ms: 60_000.0,
                ..MenuFrame::default()
            },
        );
        p
    }

    /// O fundo à parte e o resto do menu parado de `theme` (8 itens, escala 1), como a fusão
    /// os pede.
    fn still_parts(
        theme: &str,
        back: Option<bool>,
    ) -> (Option<tiny_skia::Pixmap>, tiny_skia::Pixmap) {
        let mut skin = Skin::new(builtin_catalog().resolve(theme).expect("tema pronto"));
        let l = layout(8, 1.0);
        let side = (l.center.0 * 2.0).ceil() as u32;
        let mut backdrop = tiny_skia::Pixmap::new(side, side).expect("pixmap");
        let has = skin.render_backdrop(&mut backdrop.as_mut(), &l);
        skin.set_backdrop_apart(true);
        let mut body = tiny_skia::Pixmap::new(side, side).expect("pixmap");
        let labels = ["a", "b", "c", "d", "e", "f", "g", "h"];
        skin.render_menu_frame(
            &mut body.as_mut(),
            &l,
            &labels,
            &[None; 8],
            None,
            back,
            MenuFrame {
                since_open_ms: 60_000.0,
                ..MenuFrame::default()
            },
        );
        (has.then_some(backdrop), body)
    }

    type Parts = (Option<tiny_skia::Pixmap>, tiny_skia::Pixmap);

    fn part_level(p: &Parts) -> FusionLevel<'_> {
        FusionLevel {
            backdrop: p.0.as_ref().map(|b| b.as_ref()),
            body: p.1.as_ref(),
            size: (p.1.width(), p.1.height()),
            origin: (0, 0),
        }
    }

    fn fused(from: FusionLevel, to: FusionLevel, look: &FusionLook) -> tiny_skia::Pixmap {
        let mut out = tiny_skia::Pixmap::new(from.size.0, from.size.1).expect("pixmap");
        compose_fusion(
            &mut out.as_mut(),
            from,
            to,
            look,
            &mut FusionScratch::default(),
        );
        out
    }

    /// `cubic-bezier(x1, y1, x2, y2)` do CSS em `t`, resolvido à parte (bisseção em x), para
    /// conferir a curva da fusão sem usar a mesma implementação.
    fn css_bezier((x1, y1, x2, y2): (f32, f32, f32, f32), t: f32) -> f32 {
        let at = |a: f64, b: f64, s: f64| {
            3.0 * a * s * (1.0 - s).powi(2) + 3.0 * b * s * s * (1.0 - s) + s.powi(3)
        };
        let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if at(f64::from(x1), f64::from(x2), mid) < f64::from(t) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        at(f64::from(y1), f64::from(y2), (lo + hi) / 2.0) as f32
    }

    fn solid(
        w: u32,
        h: u32,
        rgba: [u8; 4],
        rect: Option<(u32, u32, u32, u32)>,
    ) -> tiny_skia::Pixmap {
        let mut p = tiny_skia::Pixmap::new(w, h).expect("pixmap");
        for (i, px) in p.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let inside = rect.is_none_or(|(x0, y0, x1, y1)| x >= x0 && x < x1 && y >= y0 && y < y1);
            if inside {
                *px = rgba;
            }
        }
        p
    }

    fn pixel(p: &tiny_skia::Pixmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.width() + x) * 4) as usize;
        <[u8; 4]>::try_from(&p.data()[i..i + 4]).expect("pixel")
    }

    fn close(got: [u8; 4], want: [f32; 4], tol: f32) -> bool {
        (0..4).all(|c| (f32::from(got[c]) - want[c]).abs() <= tol)
    }

    #[test]
    fn fusao_segue_os_tempos_do_canvas_e_some_no_fim() {
        let start = fusion_look(0.0, FUSION_MS).expect("começo");
        assert_eq!((start.mix, start.backdrop_mix), (0.0, 0.0));
        assert_eq!(start.out_scale, 1.0);
        assert!((start.in_scale - 1.12).abs() < 1e-6);
        assert_eq!((start.out_blur, start.in_blur), (0.0, 1.0));
        // Antes do começo vale o começo; no fim e depois, acabou.
        assert_eq!(fusion_look(-5.0, FUSION_MS), Some(start));
        assert_eq!(fusion_look(FUSION_MS, FUSION_MS), None);
        assert_eq!(fusion_look(1e9, FUSION_MS), None);
        // Intensidade "Sem": troca seca.
        assert_eq!(fusion_look(0.0, 0.0), None);
        assert_eq!(fusion_look(0.0, f32::NAN), None);
        let end = fusion_look(FUSION_MS - 0.01, FUSION_MS).expect("quase no fim");
        assert!(end.mix > 0.99 && (end.out_scale - 0.85).abs() < 0.01);
        assert!((end.in_scale - 1.0).abs() < 0.01 && end.in_blur < 0.01);
        // Em todo instante: fundo linear (`zBg`), formas e desfoque na curva (`zA`/`zB`).
        for k in 0..36 {
            let ms = k as f32 * 10.0;
            let look = fusion_look(ms, FUSION_MS).expect("no meio");
            let t = ms / FUSION_MS;
            let e = css_bezier(FUSION_EASE, t);
            assert!((look.backdrop_mix - t).abs() < 1e-5, "{ms}: {look:?}");
            assert!((look.mix - e).abs() < 2e-3, "{ms}: {look:?} {e}");
            assert!((look.out_blur - e).abs() < 2e-3 && (look.in_blur - (1.0 - e)).abs() < 2e-3);
        }
        // A duração acompanha o tempo; a amplitude não mexe nela.
        let mut skin = Skin::new(Theme::toolbox());
        assert_eq!(skin.fusion_ms(), FUSION_MS);
        skin.set_motion(0.55, 1.0);
        assert!((skin.fusion_ms() - FUSION_MS * 0.55).abs() < 1e-3);
        skin.set_motion(0.55, 1.45);
        assert!((skin.fusion_ms() - FUSION_MS * 0.55).abs() < 1e-3);
        skin.set_motion(0.0, 1.0);
        assert_eq!(skin.fusion_ms(), 0.0);
    }

    #[test]
    fn metade_temporal_da_fusao_segue_a_referencia() {
        // Fundos cheios (vermelho saindo, azul entrando); um quadrado branco no meio do nível
        // antigo e um verde no canto de cima do novo.
        let (w, h) = (64, 64);
        let red = solid(w, h, [255, 0, 0, 255], None);
        let blue = solid(w, h, [0, 0, 255, 255], None);
        let white = solid(w, h, [255, 255, 255, 255], Some((24, 24, 40, 40)));
        let green = solid(w, h, [0, 255, 0, 255], Some((2, 2, 16, 16)));
        fn level<'a>(
            backdrop: &'a tiny_skia::Pixmap,
            body: &'a tiny_skia::Pixmap,
        ) -> FusionLevel<'a> {
            FusionLevel {
                backdrop: Some(backdrop.as_ref()),
                body: body.as_ref(),
                size: (body.width(), body.height()),
                origin: (0, 0),
            }
        }
        let look = fusion_look(FUSION_MS / 2.0, FUSION_MS).expect("metade");
        // A referência na metade do tempo: `zBg` (linear) em 50%; `zA`/`zB` na curva, bem
        // mais adiantados.
        let e = css_bezier(FUSION_EASE, 0.5);
        assert!(e > 0.7, "{e}");
        assert!((look.backdrop_mix - 0.5).abs() < 1e-6);
        assert!((look.mix - e).abs() < 2e-3, "{look:?} {e}");
        assert!((look.out_scale - (1.0 - 0.15 * e)).abs() < 2e-3);
        assert!((look.in_scale - (1.12 - 0.12 * e)).abs() < 2e-3);
        let out = fused(level(&red, &white), level(&blue, &green), &look);
        // Só fundo: a cor do meio exato, e não a da curva.
        assert!(
            close(pixel(&out, 50, 50), [127.5, 0.0, 127.5, 255.0], 2.0),
            "{:?}",
            pixel(&out, 50, 50)
        );
        // A forma antiga com opacidade `1 − e` sobre o fundo do meio.
        let old = [
            255.0 * (1.0 - e) + 127.5 * e,
            255.0 * (1.0 - e),
            255.0 * (1.0 - e) + 127.5 * e,
            255.0,
        ];
        assert!(
            close(pixel(&out, 32, 32), old, 3.0),
            "{:?} {old:?}",
            pixel(&out, 32, 32)
        );
        // A forma nova com opacidade `e`.
        let new = [127.5 * (1.0 - e), 255.0 * e, 127.5 * (1.0 - e), 255.0];
        assert!(
            close(pixel(&out, 9, 9), new, 3.0),
            "{:?} {new:?}",
            pixel(&out, 9, 9)
        );
        // A forma antiga encolhe em volta do centro: a borda dela (x = 24) já é só fundo.
        let edge = pixel(&out, 24, 32);
        assert!(close(edge, [127.5, 0.0, 127.5, 255.0], 3.0), "{edge:?}");
    }

    #[test]
    fn desfoque_em_degraus_de_meia_resolucao_espalha_as_formas() {
        let (w, h) = (64, 64);
        let white = solid(w, h, [255, 255, 255, 255], Some((24, 24, 40, 40)));
        let mut blur = FusionBlur::default();
        assert!(blur.is_empty());
        // Sem desfoque: o próprio nível, sem cálculo.
        let sharp = blur.body(white.as_ref(), 0.0, 1.0);
        assert_eq!(sharp.data().as_ptr(), white.data().as_ptr());
        assert!(blur.is_empty());
        let spread = |amount: f32, blur: &mut FusionBlur| {
            let body = blur.body(white.as_ref(), amount, 1.0);
            assert_eq!((body.width(), body.height()), (32, 32), "meia resolução");
            let level = FusionLevel {
                backdrop: None,
                body,
                size: (w, h),
                origin: (0, 0),
            };
            let look = FusionLook {
                backdrop_mix: 0.0,
                mix: 0.0,
                out_scale: 1.0,
                in_scale: 1.0,
                out_blur: amount,
                in_blur: 0.0,
            };
            let out = fused(level, level, &look);
            (pixel(&out, 32, 32)[3], pixel(&out, 21, 32)[3])
        };
        let (center_1, outside_1) = spread(0.34, &mut blur);
        let (center_3, outside_3) = spread(1.0, &mut blur);
        assert!(!blur.is_empty());
        // O meio da forma continua quase opaco; 3 px fora dela, o desfoque já chega, e mais
        // no degrau maior.
        // O canvas (gaussiana de desvio 6 num quadrado de 16 px) deixa o meio em ~67%.
        assert!(center_1 > 230, "{center_1}");
        assert!((150..=200).contains(&center_3), "{center_3}");
        assert!(
            outside_1 > 0 && outside_3 > outside_1,
            "{outside_1} {outside_3}"
        );
        blur.clear();
        assert!(blur.is_empty());
    }

    #[test]
    fn fusao_comeca_no_nivel_antigo_e_termina_no_novo() {
        let from = still_parts("bauhaus", None);
        let to = still_parts("memphis", Some(false));
        assert!(from.0.is_some() && to.0.is_some(), "os dois têm fundo");
        let whole = |theme: &str, back| still_level(theme, back, &[]);
        let near_all = |a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap| {
            a.data()
                .iter()
                .zip(b.data())
                .all(|(x, y)| x.abs_diff(*y) <= 2)
        };
        // No começo, o nível antigo inteiro (o fundo e o resto, recompostos).
        let start = fusion_look(0.0, FUSION_MS).expect("começo");
        let first = fused(part_level(&from), part_level(&to), &start);
        assert!(near_all(&first, &whole("bauhaus", None)));
        // No fim, só o novo, no tamanho dele.
        let end = FusionLook {
            backdrop_mix: 1.0,
            mix: 1.0,
            out_scale: 0.85,
            in_scale: 1.0,
            out_blur: 1.0,
            in_blur: 0.0,
        };
        let last = fused(part_level(&from), part_level(&to), &end);
        assert!(near_all(&last, &whole("memphis", Some(false))));
    }

    #[test]
    fn meio_da_fusao_mostra_os_dois_conjuntos_de_itens() {
        // Bege (prato claro) entrando no cyberpunk (escuro), no meio do tempo.
        let from = still_parts("bege", None);
        let to = still_parts("cyberpunk", Some(false));
        let look = fusion_look(FUSION_MS / 2.0, FUSION_MS).expect("metade");
        let only = |mix: f32, backdrop_mix: f32| {
            let look = FusionLook {
                mix,
                backdrop_mix,
                ..look
            };
            fused(part_level(&from), part_level(&to), &look)
        };
        let mid = fused(part_level(&from), part_level(&to), &look);
        // Os itens de cada lado aparecem: onde o corpo novo é opaco, o quadro do meio difere
        // do que só teria o antigo (`mix` 0); onde o antigo é opaco e o novo não pinta, difere
        // do que só teria o novo (`mix` 1). O fundo é o do meio nos três.
        let without_new = only(0.0, look.backdrop_mix);
        let without_old = only(1.0, look.backdrop_mix);
        let px = |p: &tiny_skia::Pixmap| p.data().as_chunks::<4>().0.to_vec();
        let (mid_px, no_new, no_old) = (px(&mid), px(&without_new), px(&without_old));
        let (old_px, new_px) = (px(&from.1), px(&to.1));
        let differs = |a: [u8; 4], b: [u8; 4]| (0..3).any(|c| a[c].abs_diff(b[c]) > 8);
        let (mut old_seen, mut new_seen) = (0, 0);
        for i in 0..mid_px.len() {
            if new_px[i][3] >= 240 && differs(mid_px[i], no_new[i]) {
                new_seen += 1;
            }
            if old_px[i][3] >= 240 && new_px[i][3] == 0 && differs(mid_px[i], no_old[i]) {
                old_seen += 1;
            }
        }
        assert!(old_seen > 200, "itens antigos: {old_seen} px");
        assert!(new_seen > 200, "itens novos: {new_seen} px");
        // Os dois conjuntos aparecem: o quadro do meio difere dos dois extremos.
        assert_ne!(mid.data(), only(0.0, 0.0).data());
        assert_ne!(mid.data(), only(1.0, 1.0).data());
    }

    #[test]
    fn destaque_pinta_so_o_item_com_a_cor_e_a_forma_proprias() {
        let red = toolbox_core::theme::Rgba::new(229, 72, 77, 255);
        let reds = |p: &tiny_skia::Pixmap| {
            p.data()
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] == 255 && px[0].abs_diff(229) < 6 && px[1].abs_diff(72) < 6)
                .count()
        };
        for theme in ["toolbox", "jellykit", "bauhaus", "fosforo"] {
            let plain = still_level(theme, None, &[]);
            let own = Highlight {
                color: Some(red),
                shape: None,
            };
            let marked = still_level(theme, None, &[Highlight::default(), own]);
            assert!(
                reds(&marked) > reds(&plain) + 150,
                "{theme}: {} -> {}",
                reds(&plain),
                reds(&marked)
            );
            // Só o item 1 muda: o item 5, do outro lado, fica igual.
            let l = layout(8, 1.0);
            let w = plain.width() as usize;
            let (cx, cy) = (l.center.0, l.center.1);
            let at = |p: &tiny_skia::Pixmap, x: f32, y: f32| {
                let i = (y as usize * w + x as usize) * 4;
                p.data()[i..i + 4].to_vec()
            };
            let r = 0.5 * (l.inner_radius + l.outer_radius);
            let angle = 5.0 * TAU / 8.0 - FRAC_PI_2;
            let (x, y) = (cx + r * angle.cos(), cy + r * angle.sin());
            assert_eq!(at(&plain, x, y), at(&marked, x, y), "{theme}");
        }
        // A forma troca a do tema.
        let square = Highlight {
            color: None,
            shape: Some(toolbox_core::theme::ItemShape::Square),
        };
        let circle = Highlight {
            color: None,
            shape: Some(toolbox_core::theme::ItemShape::Circle),
        };
        assert_ne!(
            still_level("jellykit", None, &[square]).data(),
            still_level("jellykit", None, &[circle]).data()
        );
    }

    #[test]
    fn forma_propria_vale_tambem_nas_fatias_do_tema_toolbox() {
        let shaped = |shape| Highlight {
            color: None,
            shape: Some(shape),
        };
        let plain = still_level("toolbox", None, &[]);
        let square = still_level(
            "toolbox",
            None,
            &[shaped(toolbox_core::theme::ItemShape::Square)],
        );
        let circle = still_level(
            "toolbox",
            None,
            &[shaped(toolbox_core::theme::ItemShape::Circle)],
        );
        let l = layout(8, 1.0);
        let w = plain.width() as usize;
        let at = |p: &tiny_skia::Pixmap, (x, y): (f32, f32)| {
            let i = (y.round() as usize * w + x.round() as usize) * 4;
            <[u8; 4]>::try_from(&p.data()[i..i + 4]).expect("pixel")
        };
        let (cx, cy) = l.center;
        // O item 0 fica em cima, centrado a 117 px do centro. Perto da borda de fora, ainda
        // dentro da fatia, mas fora da caixa: só a fatia pinta ali.
        let rim = (cx, cy - 174.0);
        // Canto da caixa (dentro do quadrado, fora do círculo, e também dentro da fatia).
        let corner = (cx - 32.0, cy - 117.0 - 32.0);
        // A fatia é quase opaca; fora dela (e da caixa) o quadro é transparente.
        let alpha = |p: &tiny_skia::Pixmap, pt| at(p, pt)[3];
        assert!(alpha(&plain, rim) > 200, "a fatia pinta a borda");
        assert_eq!(
            alpha(&square, rim),
            0,
            "o quadrado não chega à borda da fatia"
        );
        assert_eq!(alpha(&circle, rim), 0);
        let near = |a: [u8; 4], b: [u8; 4]| (0..4).all(|c| a[c].abs_diff(b[c]) <= 3);
        assert!(
            near(at(&square, corner), at(&plain, corner)),
            "o quadrado pinta o canto com a cor do item"
        );
        assert!(alpha(&circle, corner) < 100, "o círculo não pinta o canto");
        assert_ne!(square.data(), circle.data());
        // Só o item 0 muda: o item 4, do outro lado, fica igual.
        let opposite = (cx, cy + 150.0);
        assert_eq!(at(&square, opposite), at(&plain, opposite));
        assert_eq!(at(&circle, opposite), at(&plain, opposite));
    }

    #[test]
    fn draw_text_corta_com_reticencias_e_respeita_a_largura() {
        let mut pixmap = tiny_skia::Pixmap::new(200, 40).expect("pixmap");
        let full = text_width_px("histórico de clipboard", 14.0);
        assert!(full > 60.0);
        let drawn = draw_text(
            &mut pixmap.as_mut(),
            "histórico de clipboard",
            2.0,
            24.0,
            14.0,
            [255, 0, 0],
            1.0,
            60.0,
        );
        assert!(drawn <= 60.0 && drawn > 20.0, "{drawn}");
        // Cor opaca pré-multiplicada: nenhum canal passa do alfa.
        let px = pixmap.data().as_chunks::<4>().0;
        assert!(px.iter().any(|p| p[3] > 0));
        assert!(px.iter().all(|p| p[0] <= p[3] && p[1] == 0 && p[2] == 0));
        // Nada além da largura máxima (mais a margem de um glifo).
        assert!(
            px.iter()
                .enumerate()
                .all(|(i, p)| p[3] == 0 || (i % 200) < 2 + 60 + 2)
        );
    }
    /// Pílula desenhada em `scale`, no tamanho que `pill_size` pede.
    fn pill(label: &str, scale: f32, phase: f32) -> tiny_skia::Pixmap {
        let (w, h) = pill_size(label);
        let mut p = tiny_skia::Pixmap::new(
            (w as f32 * scale).ceil() as u32,
            (h as f32 * scale).ceil() as u32,
        )
        .expect("pixmap");
        render_pill(&mut p.as_mut(), label, scale, phase);
        p
    }
    #[test]
    fn pill_size_follows_the_label_and_has_a_ceiling() {
        let (short, h) = pill_size("Lendo texto…");
        let (long, _) = pill_size("Reescrevendo ditado…");
        assert_eq!(h, PILL_HEIGHT as u32);
        assert!(long > short, "{long} <= {short}");
        let (huge, _) = pill_size(&"x".repeat(500));
        assert!(huge as f32 <= PILL_MAX_TEXT + 80.0, "{huge}");
        // Sem rótulo, sobra o círculo do arco com as margens.
        assert!(pill_size("").0 >= (2.0 * PILL_PAD + 2.0 * PILL_SPIN_RADIUS) as u32);
    }
    #[test]
    fn pill_has_rounded_translucent_background_spinner_and_text() {
        let p = pill("Corrigindo…", 1.0, 0.0);
        let (w, h) = (p.width(), p.height());
        // Cantos arredondados: transparentes; meio: fundo translúcido.
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        assert_eq!(p.pixel(w - 1, h - 1).unwrap().alpha(), 0);
        let mid = p.pixel(w / 2, 2).unwrap();
        assert!(mid.alpha() > 200 && mid.alpha() < 255, "{}", mid.alpha());
        // Arco no topo do círculo (fase 0): azul claro.
        let top = p.pixel(20, (18.0 - PILL_SPIN_RADIUS) as u32).unwrap();
        assert!(top.blue() > 180 && top.blue() > top.red(), "{top:?}");
        // O rótulo produz pixels claros à direita do arco.
        let bright = (40..w)
            .flat_map(|x| (0..h).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                p.pixel(x, y)
                    .is_some_and(|c| c.red() > 180 && c.green() > 180)
            })
            .count();
        assert!(bright > 30, "{bright}");
        // Pré-multiplicado: nenhum canal passa do alfa.
        assert!(
            p.pixels()
                .iter()
                .all(|c| c.red() <= c.alpha() && c.green() <= c.alpha() && c.blue() <= c.alpha())
        );
    }
    #[test]
    fn pill_notice_is_amber_wider_and_static() {
        let msg = "Não deu para corrigir: a IA mudou demais o texto";
        let (w, h) = pill_notice_size(msg);
        assert_eq!(h, PILL_HEIGHT as u32);
        // Cabe a frase inteira (o rótulo comum seria cortado em PILL_MAX_TEXT).
        assert!(w > pill_size(msg).0, "{w}");
        assert!(pill_notice_size(&"x".repeat(500)).0 as f32 <= PILL_NOTICE_MAX_TEXT + 80.0);
        let mut p = tiny_skia::Pixmap::new(w, h).expect("pixmap");
        render_pill_notice(&mut p.as_mut(), msg, 1.0);
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        // Círculo âmbar à esquerda (perto da borda dele, fora do "!").
        let c = p.pixel(14, 18).unwrap();
        assert!(c.red() > 200 && c.green() > 120 && c.blue() < 80, "{c:?}");
        // Texto âmbar claro à direita.
        let warm = (40..w)
            .flat_map(|x| (0..h).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                p.pixel(x, y)
                    .is_some_and(|c| c.red() > 200 && c.blue() < 170 && c.red() > c.blue() + 60)
            })
            .count();
        assert!(warm > 30, "{warm}");
        assert!(
            p.pixels()
                .iter()
                .all(|c| c.red() <= c.alpha() && c.green() <= c.alpha() && c.blue() <= c.alpha())
        );
    }
    #[test]
    fn pill_info_is_blue_and_not_amber() {
        let msg = "15 linhas · 23 palavras · 240 caracteres";
        let (w, h) = pill_notice_size(msg);
        let mut p = tiny_skia::Pixmap::new(w, h).expect("pixmap");
        render_pill_info(&mut p.as_mut(), msg, 1.0);
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        // Círculo azul à esquerda (fora do "i").
        let c = p.pixel(14, 18).unwrap();
        assert!(c.blue() > 200 && c.red() < 120, "{c:?}");
        // Nenhum pixel âmbar; texto claro à direita.
        let amber = p
            .pixels()
            .iter()
            .filter(|c| c.red() > 200 && c.blue() < 120)
            .count();
        assert_eq!(amber, 0);
        let light = (40..w)
            .flat_map(|x| (0..h).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                p.pixel(x, y)
                    .is_some_and(|c| c.red() > 200 && c.green() > 200 && c.blue() > 200)
            })
            .count();
        assert!(light > 30, "{light}");
        assert!(
            p.pixels()
                .iter()
                .all(|c| c.red() <= c.alpha() && c.green() <= c.alpha() && c.blue() <= c.alpha())
        );
    }
    #[test]
    fn pill_color_shows_the_swatch_ring_and_text() {
        let msg = "#3DAEE9 copiado";
        let (w, h) = pill_notice_size(msg);
        let draw = |rgb: [u8; 3]| {
            let mut p = tiny_skia::Pixmap::new(w, h).expect("pixmap");
            render_pill_color(&mut p.as_mut(), msg, rgb, 1.0);
            p
        };
        let p = draw([0x3D, 0xAE, 0xE9]);
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        // Centro da amostra: exatamente a cor pedida, opaca.
        let cx = (PILL_PAD + PILL_SPIN_RADIUS) as u32;
        let c = p.pixel(cx, h / 2).unwrap();
        assert_eq!(
            (c.red(), c.green(), c.blue(), c.alpha()),
            (0x3D, 0xAE, 0xE9, 255)
        );
        // Uma cor preta continua visível: o anel claro em volta dela.
        let dark = draw([0, 0, 0]);
        let center = dark.pixel(cx, h / 2).unwrap();
        assert_eq!((center.red(), center.green(), center.blue()), (0, 0, 0));
        // A faixa do anel (2 px) cobre a linha logo abaixo da borda de cima do círculo.
        let ring = dark.pixel(cx, h / 2 - PILL_SPIN_RADIUS as u32 + 1).unwrap();
        assert!(ring.red() > 200 && ring.green() > 200, "{ring:?}");
        // A amostra muda com a cor; o texto claro fica à direita.
        assert_ne!(p.data(), dark.data());
        let light = (40..w)
            .flat_map(|x| (0..h).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                p.pixel(x, y)
                    .is_some_and(|c| c.red() > 200 && c.green() > 200 && c.blue() > 200)
            })
            .count();
        assert!(light > 30, "{light}");
        assert!(
            p.pixels()
                .iter()
                .all(|c| c.red() <= c.alpha() && c.green() <= c.alpha() && c.blue() <= c.alpha())
        );
    }
    #[test]
    fn pill_spinner_turns_with_the_phase() {
        let a = pill("Traduzindo…", 1.0, 0.0);
        let b = pill("Traduzindo…", 1.0, 0.5);
        assert_ne!(a.data(), b.data());
        // Meia volta depois, o arco está embaixo do círculo.
        let bottom = b.pixel(20, (18.0 + PILL_SPIN_RADIUS) as u32).unwrap();
        assert!(bottom.blue() > 180, "{bottom:?}");
        // Voltas inteiras não mudam nada; fase inválida não derruba.
        assert_eq!(pill("Traduzindo…", 1.0, 1.0).data(), a.data());
        let _ = pill("Traduzindo…", 1.0, f32::NAN);
    }
    #[test]
    fn recording_level_changes_pixels_and_keeps_fallback() {
        let (w, h) = pill_recording_size();
        let draw = |level| {
            let mut pix = tiny_skia::Pixmap::new(w, h).unwrap();
            render_pill_recording_level(&mut pix.as_mut(), 1.0, 0.2, level);
            pix
        };
        assert_ne!(draw(Some(0.0)).data(), draw(Some(1.0)).data());
        assert_eq!(draw(None).data(), draw(Some(f32::NAN)).data());
        assert_eq!(draw(Some(0.0)).data(), draw(Some(-1.0)).data());
        assert_eq!(draw(Some(1.0)).data(), draw(Some(2.0)).data());
    }

    #[test]
    fn pill_recording_shows_only_moving_audio_bars() {
        let (w, h) = pill_recording_size();
        let draw = |phase: f32| {
            let mut p = tiny_skia::Pixmap::new(w, h).expect("pixmap");
            render_pill_recording(&mut p.as_mut(), 1.0, phase);
            p
        };
        let a = draw(0.0);
        let b = draw(0.25);
        // Compacta: menor que a pílula com rótulo.
        assert!(w < pill_size("Gravando…").0, "{w}");
        assert_eq!(a.pixel(0, 0).unwrap().alpha(), 0);
        // Barras claras no meio, nada de vermelho nem do azul do arco.
        let light = a
            .pixels()
            .iter()
            .filter(|c| c.red() > 200 && c.green() > 200)
            .count();
        assert!(light > 40, "{light}");
        let colored = a
            .pixels()
            .iter()
            .filter(|c| c.red().abs_diff(c.blue()) > 40 || c.green().abs_diff(c.blue()) > 40)
            .count();
        assert_eq!(colored, 0);
        // As barras mexem; ciclos inteiros repetem; fase inválida não derruba.
        assert_ne!(a.data(), b.data());
        assert_eq!(draw(1.0).data(), a.data());
        let _ = draw(f32::NAN);
        assert!(
            a.pixels()
                .iter()
                .all(|c| c.red() <= c.alpha() && c.green() <= c.alpha() && c.blue() <= c.alpha())
        );
    }
    #[test]
    fn pill_scales_with_the_output() {
        let one = pill("Resumindo…", 1.0, 0.0);
        let big = pill("Resumindo…", 1.5, 0.0);
        assert_eq!(big.height(), 54);
        assert!(big.width() > one.width());
        // O rótulo também cresce: mais pixels claros.
        let bright = |p: &tiny_skia::Pixmap| {
            p.pixels()
                .iter()
                .filter(|c| c.red() > 180 && c.green() > 180)
                .count()
        };
        assert!(bright(&big) > bright(&one));
    }
    #[test]
    fn eight_directions_and_marking() {
        let l = layout(8, 1.0);
        for i in 0..8 {
            let a = i as f32 * TAU / 8.0 - FRAC_PI_2;
            for r in [100.0, 10000.0] {
                assert_eq!(hit(&l, r * a.cos(), r * a.sin()), Hit::Item(i));
            }
        }
    }
    #[test]
    fn sizes_two_to_eight() {
        for n in 2..=8 {
            let l = layout(n, 1.5);
            for i in 0..n {
                let a = i as f32 * TAU / n as f32 - FRAC_PI_2;
                assert_eq!(hit(&l, 300.0 * a.cos(), 300.0 * a.sin()), Hit::Item(i));
            }
        }
    }
    #[test]
    fn center_invalid_and_boundary() {
        let l = layout(8, 1.0);
        assert_eq!(hit(&l, 0.0, 0.0), Hit::Center);
        assert_eq!(hit(&l, 0.0, -43.99), Hit::Center);
        assert_eq!(hit(&l, 0.0, -44.0), Hit::Item(0));
        assert_eq!(hit(&l, f32::NAN, 1.0), Hit::Outside);
        assert_eq!(hit(&layout(0, 1.0), 100.0, 0.0), Hit::Outside);
        assert_eq!(layout(8, f32::NAN).scale, 1.0);
    }
    #[test]
    fn icon_buffer_is_validated() {
        assert!(RadialIcon::new(2, 2, vec![0; 16]).is_some());
        assert!(RadialIcon::new(2, 2, vec![0; 15]).is_none());
        assert!(RadialIcon::new(0, 2, vec![]).is_none());
        assert_eq!(icon_px(&layout(8, 1.0)), 28);
        assert_eq!(icon_px(&layout(8, 1.5)), 42);
    }
    #[test]
    fn icon_is_drawn_above_the_label_and_only_for_its_slice() {
        let l = layout(8, 1.0);
        let icon = RadialIcon::new(28, 28, [255, 0, 0, 255].repeat(28 * 28)).unwrap();
        let mut with = tiny_skia::Pixmap::new(392, 392).unwrap();
        let mut icons: Vec<Option<&RadialIcon>> = vec![None; 8];
        icons[0] = Some(&icon);
        render_with_icons(&mut with.as_mut(), &l, &["A"; 8], &icons, None, 1.0);
        let mut without = tiny_skia::Pixmap::new(392, 392).unwrap();
        render(&mut without.as_mut(), &l, &["A"; 8], None, 1.0);
        // Fatia 0 no topo: âncora (196, 79); o ícone fica 15 px acima.
        let red = with.pixel(196, 64).unwrap();
        assert_eq!((red.red(), red.green(), red.blue()), (255, 0, 0));
        assert_ne!(without.pixel(196, 64).unwrap().red(), 255);
        // Fatia 4 (embaixo) não ganha ícone: pixel idêntico nos dois.
        assert_eq!(
            with.pixel(196, 392 - 79 - 15),
            without.pixel(196, 392 - 79 - 15)
        );
        // Animação em zero continua transparente.
        render_with_icons(&mut with.as_mut(), &l, &["A"; 8], &icons, None, 0.0);
        assert!(with.pixels().iter().all(|p| p.alpha() == 0));
    }
    #[test]
    fn glyph_cache_is_reused_between_frames() {
        let l = layout(2, 1.0);
        let mut p = tiny_skia::Pixmap::new(392, 392).unwrap();
        let size = |p: &mut tiny_skia::Pixmap| {
            render(&mut p.as_mut(), &l, &["Copiar", "Colar"], None, 1.0);
            GLYPHS.with(|c| c.borrow().len())
        };
        let first = size(&mut p);
        assert!(first > 0);
        assert_eq!(size(&mut p), first);
    }
    #[test]
    fn renders_transparency_highlight_and_text() {
        let l = layout(8, 1.0);
        let mut p = tiny_skia::Pixmap::new(392, 392).unwrap();
        render(
            &mut p.as_mut(),
            &l,
            &[
                "Ditado",
                "Correção",
                "Copiar",
                "Colar",
                "Terminal",
                "Arquivos",
                "Configuração",
                "Cancelar",
            ],
            Some(0),
            1.0,
        );
        assert_eq!(p.pixel(196, 196).unwrap().alpha(), 0);
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        let top = p.pixel(196, 40).unwrap();
        let bottom = p.pixel(196, 350).unwrap();
        assert!(top.blue() > bottom.blue());
        assert!(default_face().is_some());
        let bright = p
            .pixels()
            .iter()
            .filter(|p| p.red() > 180 && p.green() > 180)
            .count();
        assert!(bright > 100, "rótulos precisam produzir pixels claros");
        render(&mut p.as_mut(), &l, &[], None, 0.0);
        assert!(p.pixels().iter().all(|p| p.alpha() == 0));
    }
    #[test]
    fn back_arrow_only_in_submenu_and_highlights() {
        let l = layout(4, 1.0);
        let mut p = tiny_skia::Pixmap::new(392, 392).unwrap();
        let labels = ["Um", "Dois", "Três", "Quatro"];
        // Menu raiz: centro vazio, como antes.
        render_menu(&mut p.as_mut(), &l, &labels, &[], None, None, 1.0);
        assert_eq!(p.pixel(196, 196).unwrap().alpha(), 0);
        assert_eq!(p.pixel(196, 220).unwrap().alpha(), 0);
        // Submenu: disco opaco com a seta clara (haste no centro, ponta à esquerda).
        render_menu(&mut p.as_mut(), &l, &labels, &[], None, Some(false), 1.0);
        let shaft = p.pixel(196, 196).unwrap();
        assert!(shaft.alpha() > 200 && shaft.red() > 180, "{shaft:?}");
        let tip = p.pixel(186, 196).unwrap();
        assert!(tip.red() > 180, "{tip:?}");
        let disc = p.pixel(196, 220).unwrap();
        assert!(disc.alpha() > 200 && disc.red() < 60, "{disc:?}");
        // A seta aponta para a esquerda: acima da ponta há traço, à direita não.
        assert!(p.pixel(192, 189).unwrap().red() > 120);
        assert!(p.pixel(202, 189).unwrap().red() < 60);
        // Realçado: o disco fica azul, como a fatia escolhida.
        render_menu(&mut p.as_mut(), &l, &labels, &[], None, Some(true), 1.0);
        let lit = p.pixel(196, 220).unwrap();
        assert!(lit.blue() > disc.blue() + 50, "{lit:?} vs {disc:?}");
        // Animação no começo: nada desenhado.
        render_menu(&mut p.as_mut(), &l, &labels, &[], None, Some(true), 0.0);
        assert!(p.pixels().iter().all(|p| p.alpha() == 0));
    }

    #[test]
    fn builtin_window_tokens_carry_each_theme_identity() {
        let catalog = super::builtin_catalog();
        for (name, _) in BUILTIN_THEMES {
            let theme = catalog.resolve(name).expect("tema embutido");
            let w = &theme.window;
            assert!(w.border_width > 0.0 && w.opacity >= 0.5, "{name}");
            assert_ne!(w.ok, w.danger, "{name}: diff sem contraste");
        }
        // Os temas de sombra dura levam a sombra para as janelas.
        for name in ["memphis", "pixel", "bauhaus"] {
            let w = catalog.resolve(name).expect("tema").window;
            assert!(w.shadow.is_visible() && w.border_width >= 3.0, "{name}");
            assert_eq!(w.opacity, 1.0, "{name}");
        }
        // Tema sem os campos novos fica com o visual de antes.
        let base = toolbox_core::Theme::toolbox().window;
        assert!(!base.shadow.is_visible());
        assert_eq!((base.border_width, base.opacity), (1.0, 0.97));
    }

    fn builtin_catalog() -> toolbox_core::theme::ThemeCatalog {
        let mut catalog = toolbox_core::theme::ThemeCatalog::new();
        for (name, source) in BUILTIN_THEMES {
            catalog
                .add_builtin(name, source)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        catalog
    }

    /// Famílias que o tema cita: a base e as próprias de rótulo, centro, pílula e selo.
    fn theme_families(theme: &toolbox_core::theme::Theme) -> Vec<String> {
        let mut families = vec![theme.font.family.clone()];
        families.extend(
            [
                &theme.label.font,
                &theme.center.font,
                &theme.pill.font,
                &theme.item.badge.font,
            ]
            .into_iter()
            .flatten()
            .cloned(),
        );
        families
    }

    #[test]
    fn todo_tema_embutido_valida_resolve_a_heranca_e_carrega_a_fonte() {
        let catalog = builtin_catalog();
        let default = toolbox_core::theme::Theme::toolbox();
        assert_eq!(BUILTIN_THEMES.len(), 10);
        for (name, _) in BUILTIN_THEMES {
            assert!(toolbox_core::theme::is_valid_theme_name(name), "{name}");
            let theme = catalog
                .resolve(name)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(theme.name, *name);
            assert_ne!(theme.title, default.title, "{name} sem nome de exibição");
            assert_ne!(
                theme.palette, default.palette,
                "{name} herdou a paleta inteira"
            );
            for family in theme_families(&theme) {
                let font = theme_font(&family, theme.font.weight)
                    .unwrap_or_else(|| panic!("{name}: fonte `{family}` não embutida"));
                // Subconjunto Latin-1: acentos do português e a reticência das pílulas.
                for c in "Ditado ação Área à ç õ É…".chars().filter(|c| *c != ' ') {
                    assert_ne!(
                        font.lookup_glyph_index(c),
                        0,
                        "{name}/{family}: falta `{c}`"
                    );
                }
            }
        }
    }

    #[test]
    fn quatro_versoes_dos_temas_prontos_seguem_o_canvas() {
        use toolbox_core::theme::VariantLetter;
        let reference = include_str!("../../../docs/research/fase5-canvas/anim.py");
        let dictionary = reference.split("V = {").nth(1).expect("dicionário V");
        let catalog = builtin_catalog();
        for (name, pack) in [
            ("toolbox", VariantLetter::D),
            ("jellykit", VariantLetter::C),
            ("comando", VariantLetter::D),
            ("fosforo", VariantLetter::D),
            ("bauhaus", VariantLetter::A),
            ("pixel", VariantLetter::D),
            ("memphis", VariantLetter::D),
            ("cyberpunk", VariantLetter::A),
            ("blocos", VariantLetter::B),
            ("bege", VariantLetter::A),
            ("noturno", VariantLetter::B),
        ] {
            let theme = catalog.resolve(name).expect(name);
            assert_eq!(theme.motion.pack, Some(pack), "{name}");
            assert_eq!(theme.motion.variants.len(), 4, "{name}");
            let marker = format!(" '{name}': [");
            let rows: Vec<_> = dictionary
                .split(&marker)
                .nth(1)
                .expect(name)
                .lines()
                .skip(1)
                .take(4)
                .collect();
            for (index, (variant, row)) in theme.motion.variants.iter().zip(rows).enumerate() {
                for (field, value) in [
                    ("name", variant.name.clone()),
                    ("open", format!("{:?}", variant.open).to_lowercase()),
                    ("close", format!("{:?}", variant.close).to_lowercase()),
                    ("focus", format!("{:?}", variant.focus).to_lowercase()),
                    ("select", format!("{:?}", variant.select).to_lowercase()),
                    ("loop", format!("{:?}", variant.ambient).to_lowercase()),
                    ("pill", format!("{:?}", variant.pill).to_lowercase()),
                    ("bars", format!("{:?}", variant.bars).to_lowercase()),
                ] {
                    assert!(
                        row.contains(&format!("{field}='{value}'")),
                        "{name}/{index}/{field}: {value}"
                    );
                }
                assert_eq!(variant.burst, row.contains("burst=True"), "{name}/{index}");
                let mut chosen = theme.clone();
                chosen.motion.pack = VariantLetter::from_index(index);
                chosen.resolved_motion().expect("versão válida");
            }
            let mut version_a = theme.clone();
            version_a.motion.pack = Some(VariantLetter::A);
            let motion = version_a.resolved_motion().expect("versão A");
            assert_eq!(motion.open_ms, theme.animation.duration_ms, "{name}");
            assert_eq!(motion.stagger_ms, theme.animation.stagger_ms, "{name}");
            // Os tempos das versões prontas independem de [animation].
            let before = theme.resolved_motion().expect("pacote");
            let mut changed = theme.clone();
            changed.animation.open = toolbox_core::theme::OpenAnimation::Drop;
            changed.animation.duration_ms = 999;
            changed.animation.stagger_ms = 999;
            assert_eq!(before, changed.resolved_motion().expect("pacote"));
        }
    }

    #[test]
    fn usuario_escolhe_so_o_pacote_da_base_jellykit() {
        use toolbox_core::theme::{OpenMotion, VariantLetter};
        let mut catalog = builtin_catalog();
        catalog
            .add_user(
                "minha-geleia",
                "base = \"jellykit\"\n[motion]\npack = \"a\"\n",
            )
            .expect("tema");
        let theme = catalog.resolve("minha-geleia").expect("herança");
        assert_eq!(theme.motion.variants.len(), 4);
        assert_eq!(theme.motion.pack, Some(VariantLetter::A));
        assert_eq!(
            theme.resolved_motion().expect("pacote A").open,
            OpenMotion::Elastic
        );
    }

    #[test]
    fn nomes_de_exibicao_dos_temas_prontos() {
        let catalog = builtin_catalog();
        let titles: Vec<_> = BUILTIN_THEMES
            .iter()
            .map(|(name, _)| catalog.resolve(name).map(|t| t.title))
            .collect::<Result<_, _>>()
            .expect("temas prontos");
        assert_eq!(
            titles,
            [
                "Bauhaus",
                "Bege",
                "Blocos",
                "Comando",
                "Cyberpunk",
                "Fósforo",
                "Jellykit",
                "Memphis",
                "Noturno",
                "Pixel"
            ]
        );
    }

    #[test]
    fn tema_do_usuario_herda_de_um_tema_pronto() {
        let mut catalog = builtin_catalog();
        catalog
            .add_user(
                "meu-fosforo",
                "base = \"fosforo\"\n[palette]\naccent = \"#ffb000\"\n",
            )
            .expect("tema do usuário");
        let theme = catalog.resolve("meu-fosforo").expect("herança");
        let fosforo = catalog.resolve("fosforo").expect("fosforo");
        assert_eq!(theme.font, fosforo.font);
        assert_eq!(theme.label, fosforo.label);
        // `@accent` resolvido depois da herança: o foco segue a cor nova.
        assert_eq!(theme.item_focus.fill.values(), ["#ffb000".parse().unwrap()]);
        assert!(theme_font(&theme.font.family, theme.font.weight).is_some());
        // Um tema pronto não pode ser sobrescrito pelo usuário.
        assert!(catalog.add_user("fosforo", "").is_err());
    }

    #[test]
    fn tema_padrao_carrega_o_fira_sans() {
        let theme = toolbox_core::theme::Theme::toolbox();
        assert!(theme_font(&theme.font.family, theme.font.weight).is_some());
    }

    #[test]
    fn fonte_carrega_sob_demanda_e_e_compartilhada_enquanto_viva() {
        assert!(theme_font("Comic Sans", 400).is_none());
        // Sem diferenciar maiúsculas e com o peso mais próximo do embutido.
        let a = theme_font("inter", 900).expect("Inter");
        let b = theme_font("Inter", 500).expect("Inter");
        assert!(
            Arc::ptr_eq(&a, &b),
            "a mesma família viva não é lida duas vezes"
        );
        drop((a, b));
        assert!(theme_font("INTER", 100).is_some());
        let families: Vec<_> = embedded_font_families().collect();
        for family in &families {
            assert_eq!(
                families
                    .iter()
                    .filter(|f| f.eq_ignore_ascii_case(family))
                    .count(),
                1,
                "{family} repetida"
            );
        }
    }

    // ------------------------------------------------------------------ referência do padrão

    /// FNV-1a de 64 bits: identidade dos pixels sem guardar imagens no repositório.
    fn fnv(data: &[u8]) -> u64 {
        data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// Cenas do desenho legado (menu, voltar, ícones, pílulas) com o hash de cada uma.
    fn legacy_scenes() -> Vec<(String, u64)> {
        let mut out = Vec::new();
        let labels = [
            "Ditado",
            "Correção de texto com IA e mais um pouco",
            "Copiar",
            "Colar",
            "Área de transferência",
            "Arquivos",
            "Configuração",
            "Cancelar",
        ];
        let icon = RadialIcon::new(4, 4, [200, 10, 10, 255].repeat(16)).expect("ícone");
        for scale in [1.0_f32, 1.25, 2.0] {
            for n in [1_usize, 3, 8] {
                for hovered in [None, Some(0), Some(n - 1)] {
                    for back in [None, Some(false), Some(true)] {
                        for t in [0.05_f32, 0.5, 1.0] {
                            let l = layout(n, scale);
                            let side = (l.center.0 * 2.0).ceil() as u32;
                            let mut p = tiny_skia::Pixmap::new(side, side).expect("pixmap");
                            let mut icons: Vec<Option<&RadialIcon>> = vec![None; n];
                            icons[0] = Some(&icon);
                            render_menu(
                                &mut p.as_mut(),
                                &l,
                                &labels[..n],
                                &icons,
                                hovered,
                                back,
                                t,
                            );
                            out.push((
                                format!("menu s{scale} n{n} h{hovered:?} b{back:?} t{t}"),
                                fnv(p.data()),
                            ));
                        }
                    }
                }
            }
        }
        let sized = |(w, h): (u32, u32), scale: f32| {
            tiny_skia::Pixmap::new(
                (w as f32 * scale).ceil() as u32,
                (h as f32 * scale).ceil() as u32,
            )
            .expect("pixmap")
        };
        for scale in [1.0_f32, 1.1, 1.5, 2.0] {
            for phase in [0.0_f32, 0.37, 0.9] {
                for label in ["Corrigindo…", "Reescrevendo ditado com cuidado…", ""] {
                    let mut p = sized(pill_size(label), scale);
                    render_pill(&mut p.as_mut(), label, scale, phase);
                    out.push((format!("pill s{scale} f{phase} {label}"), fnv(p.data())));
                }
                for level in [None, Some(0.0), Some(0.6)] {
                    let mut p = sized(pill_recording_size(), scale);
                    render_pill_recording_level(&mut p.as_mut(), scale, phase, level);
                    out.push((format!("rec s{scale} f{phase} {level:?}"), fnv(p.data())));
                }
            }
            let msg = "Não deu para corrigir: a IA mudou demais o texto";
            let mut p = sized(pill_notice_size(msg), scale);
            render_pill_notice(&mut p.as_mut(), msg, scale);
            out.push((format!("notice s{scale}"), fnv(p.data())));
            let mut p = sized(pill_notice_size(msg), scale);
            render_pill_info(&mut p.as_mut(), msg, scale);
            out.push((format!("info s{scale}"), fnv(p.data())));
            let mut p = sized(pill_notice_size("#3DAEE9 copiado"), scale);
            render_pill_color(&mut p.as_mut(), "#3DAEE9 copiado", [61, 174, 233], scale);
            out.push((format!("color s{scale}"), fnv(p.data())));
        }
        let mut p = tiny_skia::Pixmap::new(300, 40).expect("pixmap");
        draw_text(
            &mut p.as_mut(),
            "Histórico — ação",
            3.0,
            25.0,
            13.0,
            [10, 200, 30],
            0.8,
            90.0,
        );
        out.push(("text".into(), fnv(p.data())));
        out
    }

    /// O pacote atual com movimento desativado preserva os pixels da API legada.
    #[test]
    fn pacote_padrao_sem_movimento_preserva_os_pixels_legados() {
        let mut skin = Skin::toolbox();
        skin.set_motion(0.0, 1.0);
        for scale in [1.0, 1.25, 2.0] {
            for n in [1, 3, 8] {
                let l = layout(n, scale);
                let side = (l.center.0 * 2.0).ceil() as u32;
                for hovered in [None, Some(0), Some(n - 1)] {
                    for back in [None, Some(false), Some(true)] {
                        let mut old = tiny_skia::Pixmap::new(side, side).expect("quadro");
                        let mut new = old.clone();
                        let labels = vec!["Ditado"; n];
                        let icon =
                            RadialIcon::new(4, 4, [200, 10, 10, 255].repeat(16)).expect("ícone");
                        let icons = vec![Some(&icon); n];
                        render_menu(&mut old.as_mut(), &l, &labels, &icons, hovered, back, 1.0);
                        skin.render_menu(
                            &mut new.as_mut(),
                            &l,
                            &labels,
                            &icons,
                            hovered,
                            back,
                            5000.0,
                        );
                        assert_eq!(
                            fnv(old.data()),
                            fnv(new.data()),
                            "s{scale} n{n} h{hovered:?} b{back:?}"
                        );
                    }
                }
            }
        }
    }

    /// O tema padrão desenha exatamente como antes dos temas: 328 cenas (menu, voltar,
    /// ícones, pílulas, texto) com o hash registrado antes da troca, no commit 39a5e3e.
    #[test]
    fn tema_padrao_sai_igual_ao_desenho_anterior() {
        let scenes = legacy_scenes();
        let all = scenes.iter().fold(0_u64, |h, (_, v)| h.rotate_left(7) ^ v);
        assert_eq!(scenes.len(), 328);
        assert_eq!(
            all, 0x8d96_8f4b_b290_a881,
            "o padrão mudou: compare `dump_legacy_golden` com a saída de antes"
        );
    }

    #[test]
    #[ignore = "imprime os hashes das cenas do padrão; para achar a que mudou"]
    fn dump_legacy_golden() {
        let scenes = legacy_scenes();
        let all = scenes.iter().fold(0_u64, |h, (_, v)| h.rotate_left(7) ^ v);
        println!("CENAS {} TOTAL {all:#018x}", scenes.len());
        for (name, hash) in scenes {
            println!("{hash:#018x} {name}");
        }
    }

    #[test]
    fn descricao_fica_do_lado_de_fora_do_item() {
        let size = (200.0, 40.0);
        // Topo: centrada na horizontal, acima do anel.
        let (x, y) = description_offset(8, 0, size);
        assert_eq!((x, y + size.1), (-100.0, -DESCRIPTION_ANCHOR));
        // Direita: começa depois do anel, centrada na altura.
        let (x, y) = description_offset(8, 2, size);
        assert!((x - DESCRIPTION_ANCHOR).abs() < 1e-3 && (y + 20.0).abs() < 1e-3);
        // Esquerda: termina antes do anel.
        let (x, _) = description_offset(8, 6, size);
        assert!((x + size.0 + DESCRIPTION_ANCHOR).abs() < 1e-3);
        // Diagonal de baixo à direita: abaixo e à direita do ponto de encosto.
        let (x, y) = description_offset(8, 3, size);
        assert!(x > 0.0 && y > 0.0);
        // Nunca invade o anel na direção do item.
        for n in 1..=8 {
            for i in 0..n {
                let (x, y) = description_offset(n, i, size);
                let nearest = ((0.0f32).clamp(x, x + size.0), (0.0f32).clamp(y, y + size.1));
                let a = TAU * i as f32 / n as f32;
                let along = nearest.0 * a.sin() - nearest.1 * a.cos();
                assert!(along >= DESCRIPTION_ANCHOR - 1e-3 || nearest.0.hypot(nearest.1) > 150.0);
            }
        }
    }

    #[test]
    fn caixa_de_descricao_usa_as_cores_do_tema_e_quebra_linhas() {
        for name in ["toolbox", "cyberpunk", "bege"] {
            let skin = Skin::new(builtin_catalog().resolve(name).expect(name));
            let curta = "Copia a seleção";
            let longa = "Converte o horário Unix selecionado em data por extenso, com o dia da semana e o mês escritos";
            let (w1, h1) = skin.description_size(curta);
            let (w2, h2) = skin.description_size(longa);
            assert!(w1 > 0 && h1 > 0, "{name}");
            assert!(h2 > h1, "{name}: o texto longo quebra em mais linhas");
            assert!(w2 <= 240 + 2 * 12 + 8, "{name}: largura limitada ({w2})");
            assert_eq!(skin.description_size(""), (0, 0));
            for scale in [1.0f32, 2.0] {
                let (pw, ph) = (
                    (w2 as f32 * scale).ceil() as u32,
                    (h2 as f32 * scale).ceil() as u32,
                );
                let mut p = tiny_skia::Pixmap::new(pw, ph).expect("pixmap");
                skin.render_description(&mut p.as_mut(), longa, scale);
                let fill = skin.theme().pill.fill;
                let text = skin.theme().pill.text.rgb();
                // Dentro da borda e antes do texto (que para a 12 px lógicos da direita).
                let inset = ((skin.theme().pill.border_width + 2.0) * scale) as u32 + 1;
                let px = p.pixel(pw - inset, ph / 2).expect("pixel");
                if fill.a == 255 {
                    assert_eq!(
                        [px.red(), px.green(), px.blue()],
                        fill.rgb(),
                        "{name}: fundo da pílula"
                    );
                }
                let near_text = p.pixels().iter().any(|c| {
                    c.alpha() == 255
                        && [c.red(), c.green(), c.blue()]
                            .iter()
                            .zip(text)
                            .all(|(a, b)| a.abs_diff(b) < 24)
                });
                assert!(near_text, "{name}: texto na cor do tema");
            }
        }
    }
}

pub mod thumbnail_layout;

#[cfg(test)]
mod thumbnail_layout_tests {
    use crate::thumbnail_layout::{THUMBNAILS_PER_PAGE, ThumbnailLayout};

    #[test]
    fn page_holds_up_to_twenty_windows() {
        assert_eq!(THUMBNAILS_PER_PAGE, 20);
        let layout = ThumbnailLayout::new(1920.0, 1080.0, 25);
        assert_eq!(layout.count(), 20);
    }

    #[test]
    fn few_windows_are_large_and_shrink_smoothly_for_twenty() {
        let two = ThumbnailLayout::new(1920.0, 1080.0, 2);
        let three = ThumbnailLayout::new(1920.0, 1080.0, 3);
        let four = ThumbnailLayout::new(1920.0, 1080.0, 4);
        let eight = ThumbnailLayout::new(1920.0, 1080.0, 8);
        let twenty = ThumbnailLayout::new(1920.0, 1080.0, 20);

        // Poucas janelas (2–4) ocupam ~40%+ da largura do monitor.
        assert!(
            two.card(0, false).width() >= 1920.0 * 0.42,
            "n=2: {:?}",
            two.card(0, false)
        );
        assert!(
            three.card(0, false).width() >= 1920.0 * 0.38,
            "n=3: {:?}",
            three.card(0, false)
        );
        assert!(
            four.card(0, false).width() >= 1920.0 * 0.39,
            "n=4: {:?}",
            four.card(0, false)
        );
        // Com 8 e 20 janelas os cartões diminuem progressivamente, mantendo tamanho útil.
        assert!(eight.card(0, false).width() < four.card(0, false).width());
        assert!(eight.card(0, false).width() >= 480.0);
        assert!(twenty.card(0, false).width() < eight.card(0, false).width());
        assert!(twenty.card(0, false).width() >= 340.0);
    }

    #[test]
    fn adaptive_layout_invariants_across_resolutions_and_counts_one_to_twenty() {
        let resolutions = [
            (1366.0, 768.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3840.0, 2160.0),
            (1080.0, 1920.0),
            (768.0, 1366.0),
            (800.0, 600.0),
            (3440.0, 1440.0),
        ];

        for (width, height) in resolutions {
            for count in 1..=20 {
                let layout = ThumbnailLayout::new(width, height, count);
                assert_eq!(layout.count(), count);
                // O centro sempre cancela (nenhum cartão cobre o meio do monitor).
                assert_eq!(
                    layout.pointed(layout.midpoint()),
                    None,
                    "{width}x{height} count={count}: centro precisa cancelar"
                );

                let (card_w, card_h) = layout.card_size();
                // Proporção 16:10.
                assert!(
                    ((card_w / card_h) - 1.6).abs() < 0.01,
                    "{width}x{height} count={count}: proporção inesperada {card_w}x{card_h}"
                );

                for i in 0..count {
                    let normal = layout.card(i, false);
                    let focused = layout.card(i, true);

                    // Apontar para o centro de cada cartão escolhe ele; focado nunca cobre o centro de cancelar.
                    assert_eq!(
                        layout.pointed(layout.center(i)),
                        Some(i),
                        "{width}x{height} count={count} slot={i}"
                    );
                    assert!(
                        !layout.retains_focus(i, layout.midpoint()),
                        "{width}x{height} count={count} slot={i}: focado não pode cobrir o centro de cancelar ({focused:?})"
                    );

                    // Dentro do monitor (normal e focado).
                    assert!(
                        normal.left() >= 0.0
                            && normal.top() >= 0.0
                            && normal.right() <= width + 0.01
                            && normal.bottom() <= height + 0.01,
                        "{width}x{height} count={count} slot={i} normal fora: {normal:?}"
                    );
                    assert!(
                        focused.left() >= 0.0
                            && focused.top() >= 0.0
                            && focused.right() <= width + 0.01
                            && focused.bottom() <= height + 0.01,
                        "{width}x{height} count={count} slot={i} focused fora: {focused:?}"
                    );

                    // Cartão focado cresce e contém o cartão normal.
                    assert!(
                        focused.width() > normal.width() && focused.height() > normal.height(),
                        "{width}x{height} count={count} slot={i}: focado não cresceu ({normal:?} -> {focused:?})"
                    );
                    assert!(
                        focused.left() <= normal.left() + 0.05
                            && focused.top() <= normal.top() + 0.05
                            && focused.right() >= normal.right() - 0.05
                            && focused.bottom() >= normal.bottom() - 0.05,
                        "{width}x{height} count={count} slot={i}: focado não contém normal"
                    );
                    assert!(
                        focused.width() <= normal.width() * 1.16,
                        "{width}x{height} count={count} slot={i}: focado cresceu além de ~15%"
                    );

                    // Cartões normais nunca se sobrepõem e o focado nunca esconde o título do vizinho.
                    let mut nearest_gap = f32::INFINITY;
                    for j in 0..count {
                        if i == j {
                            continue;
                        }
                        let other = layout.card(j, false);
                        assert!(
                            normal.intersect(&other).is_none(),
                            "{width}x{height} count={count} sobreposição entre {i} e {j}"
                        );
                        let dx = (normal.left() - other.right())
                            .max(other.left() - normal.right())
                            .max(0.0);
                        let dy = (normal.top() - other.bottom())
                            .max(other.top() - normal.bottom())
                            .max(0.0);
                        nearest_gap = nearest_gap.min(dx.hypot(dy));

                        let title = layout.title_rect(j);
                        assert!(
                            focused.intersect(&title).is_none(),
                            "{width}x{height} count={count} focado {i} ({focused:?}) escondeu título de {j} ({title:?})"
                        );
                    }

                    // Espaçamento curto entre cartões adjacentes (exceto para n=1).
                    if count >= 2 {
                        assert!(
                            nearest_gap >= 4.0,
                            "{width}x{height} count={count} slot={i}: gap muito apertado ({nearest_gap})"
                        );
                        let max_allowed_gap = (width.min(height) * 0.09).max(60.0);
                        assert!(
                            nearest_gap <= max_allowed_gap,
                            "{width}x{height} count={count} slot={i}: cartões distantes demais ({nearest_gap} > {max_allowed_gap})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn empty_space_does_not_select_even_on_the_last_page() {
        let layout = ThumbnailLayout::new(1920.0, 1080.0, 1);
        assert_eq!(layout.pointed((960.0, 1020.0)), None);
        assert_eq!(layout.pointed(layout.center(0)), Some(0));
    }

    #[test]
    fn focused_card_retains_focus_on_expanded_edge_without_stealing_empty_space() {
        let layout = ThumbnailLayout::new(1920.0, 1080.0, 3);
        let normal = layout.card(0, false);
        let focused = layout.card(0, true);
        // Procura uma borda onde o focado realmente expandiu além do normal.
        let candidates = [
            (
                (normal.right() + focused.right()) / 2.0,
                normal.top() + normal.height() / 2.0,
            ),
            (
                (normal.left() + focused.left()) / 2.0,
                normal.top() + normal.height() / 2.0,
            ),
            (
                normal.left() + normal.width() / 2.0,
                (normal.top() + focused.top()) / 2.0,
            ),
            (
                normal.left() + normal.width() / 2.0,
                (normal.bottom() + focused.bottom()) / 2.0,
            ),
        ];
        let expanded_edge = candidates
            .into_iter()
            .find(|&p| layout.pointed(p).is_none() && layout.retains_focus(0, p))
            .expect("ao menos uma borda expandida fora dos cartões normais");
        assert_eq!(layout.pointed(expanded_edge), None);
        assert!(layout.retains_focus(0, expanded_edge));
        assert!(!layout.retains_focus(0, (focused.right() + 5.0, focused.bottom() + 5.0)));
    }

    #[test]
    fn degenerate_inputs_never_panic() {
        for (w, h, n) in [
            (0.0, 0.0, 0),
            (1.0, 1.0, 1),
            (120.0, 90.0, 20),
            (f32::NAN, f32::INFINITY, 8),
            (1920.0, 1080.0, 0),
        ] {
            let layout = ThumbnailLayout::new(w, h, n);
            let _ = layout.pointed(layout.midpoint());
            for i in 0..layout.count() {
                let _ = layout.card(i, false);
                let _ = layout.card(i, true);
                let _ = layout.title_rect(i);
            }
        }
    }
}
