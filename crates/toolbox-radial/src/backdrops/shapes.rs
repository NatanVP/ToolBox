//! Utilitários dos fundos de todas as famílias: geometria (faixas, pratos, formas dos itens,
//! estrelas, ondas), cores (misturas e matizes) e pintura (traços, brilhos, degradês, texto).
//!
//! Tudo em px físicos, antes do `transform` do desenho. As cores saem da paleta do tema, para
//! um tema do usuário da mesma família herdar as dele.

use std::f32::consts::{PI, TAU};

use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
    Pixmap, PixmapMut, Point, RadialGradient, Rect, Shader, SpreadMode, Stroke, StrokeDash,
    Transform,
};
use toolbox_core::theme::{ItemShape, Rgba, RingStyle, Theme};

use super::{BackdropCtx, ItemGeom, RING_MARGIN};
use crate::skin::{fill, paint, rounded_rect, shape_path, wedge};
use crate::{blit_line, text_width};

/// Branco puro, para brilhos e realces.
pub(super) const WHITE: Rgba = Rgba::new(255, 255, 255, 255);
/// Preto puro, para sombras.
pub(super) const BLACK: Rgba = Rgba::new(0, 0, 0, 255);

/// Pontas e junções de um traço, e o tracejado (vazio = contínuo).
#[derive(Debug, Clone, Copy)]
pub(super) struct Line<'a> {
    cap: LineCap,
    join: LineJoin,
    dash: &'a [f32],
}

impl Line<'static> {
    /// Pontas redondas e junções em quina.
    pub(super) const ROUND_ENDS: Self = Self {
        cap: LineCap::Round,
        join: LineJoin::Miter,
        dash: &[],
    };
    /// Pontas e junções redondas.
    pub(super) const ROUND: Self = Self {
        cap: LineCap::Round,
        join: LineJoin::Round,
        dash: &[],
    };
    /// Pontas retas e junções em quina.
    pub(super) const SHARP: Self = Self {
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        dash: &[],
    };
}

impl<'a> Line<'a> {
    /// Tracejado `dash` (px), com pontas redondas.
    pub(super) fn dashed(dash: &'a [f32]) -> Self {
        Self {
            cap: LineCap::Round,
            join: LineJoin::Miter,
            dash,
        }
    }
}

/// Traço de `width` px no estilo `line`.
pub(super) fn stroke(
    pix: &mut PixmapMut,
    path: &Path,
    c: Rgba,
    alpha: f32,
    width: f32,
    line: Line,
    t: Transform,
) {
    if c.is_transparent() || alpha <= 0.0 || width <= 0.0 {
        return;
    }
    let stroke = Stroke {
        width,
        line_cap: line.cap,
        line_join: line.join,
        dash: (!line.dash.is_empty())
            .then(|| StrokeDash::new(line.dash.to_vec(), 0.0))
            .flatten(),
        ..Stroke::default()
    };
    pix.stroke_path(path, &paint(c, alpha), &stroke, t, None);
}

/// Ponto a `r` do centro `c`, no ângulo `a` (0 à direita, sentido horário na tela).
pub(super) fn polar(c: (f32, f32), r: f32, a: f32) -> (f32, f32) {
    (c.0 + r * a.cos(), c.1 + r * a.sin())
}

pub(super) fn circle(c: (f32, f32), r: f32) -> Option<Path> {
    PathBuilder::from_circle(c.0, c.1, r)
}

/// Coroa entre `inner` e `outer` (para [`fill_even_odd`]).
pub(super) fn annulus(c: (f32, f32), inner: f32, outer: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.push_circle(c.0, c.1, outer);
    if inner > 0.0 {
        pb.push_circle(c.0, c.1, inner);
    }
    pb.finish()
}

/// Polígono fechado pelos pontos.
pub(super) fn closed(points: impl IntoIterator<Item = (f32, f32)>) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for (i, (x, y)) in points.into_iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    pb.finish()
}

/// Linha aberta pelos pontos.
pub(super) fn polyline(points: impl IntoIterator<Item = (f32, f32)>) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for (i, (x, y)) in points.into_iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.finish()
}

/// Arco do círculo `(c, r)` de `a0` a `a1` (radianos), como linha aberta, liso em qualquer
/// tamanho (uma amostra a cada ~3 px).
pub(super) fn arc_line(c: (f32, f32), r: f32, a0: f32, a1: f32) -> Option<Path> {
    let steps = ((r * (a1 - a0).abs() / 3.0).ceil() as usize).clamp(2, 720);
    polyline((0..=steps).map(|j| polar(c, r, a0 + (a1 - a0) * j as f32 / steps as f32)))
}

/// Círculo de raio `r` com a borda ondulada: `lobes` ondas de amplitude `amp`.
pub(super) fn wavy_circle(c: (f32, f32), r: f32, amp: f32, lobes: u32, phase: f32) -> Option<Path> {
    let steps = (lobes * 16).max(32);
    closed((0..steps).map(|j| {
        let a = j as f32 / steps as f32 * TAU;
        polar(c, r + amp * (a * lobes as f32 + phase).sin(), a)
    }))
}

/// Estrela de `points` pontas, raios `outer` e `inner`, girada `rot` radianos.
pub(super) fn star(c: (f32, f32), outer: f32, inner: f32, points: u32, rot: f32) -> Option<Path> {
    let n = points * 2;
    closed((0..n).map(|j| {
        let r = if j % 2 == 0 { outer } else { inner };
        polar(c, r, rot - PI / 2.0 + j as f32 * PI / points as f32)
    }))
}

/// Polígono regular de `sides` lados, raio `r`, girado `rot` (um vértice em `rot`).
pub(super) fn regular(c: (f32, f32), r: f32, sides: u32, rot: f32) -> Option<Path> {
    closed((0..sides).map(|j| polar(c, r, rot + j as f32 * TAU / sides as f32)))
}

/// Coração de largura ~`2 × size`, de ponta para baixo.
pub(super) fn heart(c: (f32, f32), size: f32) -> Option<Path> {
    let (x, y) = c;
    let k = size;
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + k);
    pb.cubic_to(
        x - 1.4 * k,
        y + 0.1 * k,
        x - 1.0 * k,
        y - 1.1 * k,
        x,
        y - 0.4 * k,
    );
    pb.cubic_to(x + 1.0 * k, y - 1.1 * k, x + 1.4 * k, y + 0.1 * k, x, y + k);
    pb.close();
    pb.finish()
}

/// Cobrinha (squiggle) que segue o círculo de raio `r` em volta de `c`: começa no ângulo `a`,
/// corre `len` px pela borda e ondula `waves` vezes com amplitude `amp`.
pub(super) fn squiggle_on_circle(
    c: (f32, f32),
    r: f32,
    a: f32,
    len: f32,
    amp: f32,
    waves: f32,
) -> Option<Path> {
    let steps = 28;
    polyline((0..=steps).map(|j| {
        let u = j as f32 / steps as f32;
        polar(
            c,
            r + amp * (u * waves * TAU).sin(),
            a + u * len / r.max(1.0),
        )
    }))
}

/// Cobrinha reta de `from` na direção `dir` (radianos), `len` px, `waves` ondas de `amp`.
pub(super) fn squiggle_line(
    from: (f32, f32),
    dir: f32,
    len: f32,
    amp: f32,
    waves: f32,
) -> Option<Path> {
    let (dx, dy) = (dir.cos(), dir.sin());
    let steps = 28;
    polyline((0..=steps).map(|j| {
        let u = j as f32 / steps as f32;
        let side = amp * (u * waves * TAU).sin();
        (
            from.0 + dx * u * len - dy * side,
            from.1 + dy * u * len + dx * side,
        )
    }))
}

/// Fatia horizontal `y0..y1` (relativa ao centro) do círculo de raio `r`, com as laterais
/// curvas do círculo: listras recortadas no disco sem máscara.
pub(super) fn circle_slab(c: (f32, f32), r: f32, y0: f32, y1: f32) -> Option<Path> {
    let (y0, y1) = (y0.max(-r), y1.min(r));
    if y1 <= y0 {
        return None;
    }
    let half = |y: f32| (r * r - y * y).max(0.0).sqrt();
    // Uma amostra a cada ~2 px da altura: o lado curvo sai liso.
    let steps = ((y1 - y0) / 2.0).ceil().clamp(4.0, 256.0) as usize;
    let ys: Vec<f32> = (0..=steps)
        .map(|j| y0 + (y1 - y0) * j as f32 / steps as f32)
        .collect();
    let right = ys.iter().map(|&y| (c.0 + half(y), c.1 + y));
    let left = ys.iter().rev().map(|&y| (c.0 - half(y), c.1 + y));
    closed(right.chain(left))
}

/// Ruído determinístico em `[0, 1)`: as posições "soltas" saem sempre iguais (o fundo vai
/// para o cache e os testes comparam hashes).
pub(super) fn noise(i: u32, salt: u32) -> f32 {
    let mut h = i.wrapping_mul(0x9e37_79b9) ^ salt.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Ângulo entre dois itens vizinhos.
pub(super) fn step(ctx: &BackdropCtx) -> f32 {
    TAU / ctx.items.len().max(1) as f32
}

/// Raio do círculo dos itens (o meio da faixa das pílulas).
pub(super) fn item_radius(ctx: &BackdropCtx) -> f32 {
    (ctx.inner + ctx.outer) / 2.0
}

/// Meio lado de um item em repouso.
pub(super) fn item_half(ctx: &BackdropCtx) -> f32 {
    ctx.items
        .first()
        .map_or(ctx.theme.item.size * ctx.scale, |i| i.size.0.max(i.size.1))
        / 2.0
}

/// Ângulos dos vãos entre os itens (no meio de cada par de vizinhos).
pub(super) fn gap_angles<'a>(ctx: &'a BackdropCtx<'a>) -> impl Iterator<Item = (usize, f32)> + 'a {
    let half = step(ctx) / 2.0;
    ctx.items
        .iter()
        .enumerate()
        .map(move |(i, it)| (i, it.angle + half))
}

/// `a` misturado com `b` na fração `k` (0 = `a`, 1 = `b`).
pub(super) fn mix(a: Rgba, b: Rgba, k: f32) -> Rgba {
    let k = k.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
    Rgba::new(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b), m(a.a, b.a))
}

/// `c` com o matiz girado `deg` graus (mesma saturação e luminosidade): as cores "de bala"
/// do Jellykit nascem do acento do tema.
pub(super) fn hue_shift(c: Rgba, deg: f32) -> Rgba {
    let (r, g, b) = (
        f32::from(c.r) / 255.0,
        f32::from(c.g) / 255.0,
        f32::from(c.b) / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= f32::EPSILON {
        return c;
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = (h + deg).rem_euclid(360.0);
    let ch = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = ch * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - ch / 2.0;
    let (r1, g1, b1) = match (h / 60.0) as u32 {
        0 => (ch, x, 0.0),
        1 => (x, ch, 0.0),
        2 => (0.0, ch, x),
        3 => (0.0, x, ch),
        4 => (x, 0.0, ch),
        _ => (ch, 0.0, x),
    };
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba::new(to(r1), to(g1), to(b1), c.a)
}

/// As cores próprias do tema, sem repetir: as de `item.fill` e, se forem menos de três, o
/// acento, o `muted`, a borda e o texto. Memphis dá as quatro cores pop; Bauhaus, as três
/// primárias.
pub(super) fn swatches(theme: &Theme) -> Vec<Rgba> {
    fn push(out: &mut Vec<Rgba>, c: Rgba) {
        if !c.is_transparent() && !out.iter().any(|o| (o.r, o.g, o.b) == (c.r, c.g, c.b)) {
            out.push(Rgba::new(c.r, c.g, c.b, 255));
        }
    }
    let mut out: Vec<Rgba> = Vec::new();
    for c in theme.item.fill.values() {
        push(&mut out, *c);
    }
    let p = &theme.palette;
    for c in [p.accent, p.muted, p.border, p.text] {
        if out.len() >= 3 {
            break;
        }
        push(&mut out, c);
    }
    if out.is_empty() {
        out.push(p.text);
    }
    out
}

/// Cor de preenchimento do item `index`, para não pôr atrás dele algo da mesma cor.
pub(super) fn item_fill(theme: &Theme, index: usize) -> Option<Rgba> {
    theme.item.fill.get(index).copied()
}

/// A primeira de `colors` que não tem o RGB de nenhuma de `avoid` (ou a primeira, se todas
/// tiverem).
pub(super) fn other_than(colors: &[Rgba], avoid: &[Rgba]) -> Rgba {
    let rgb = |c: &Rgba| (c.r, c.g, c.b);
    colors
        .iter()
        .find(|c| !avoid.iter().any(|a| rgb(a) == rgb(c)))
        .or(colors.first())
        .copied()
        .unwrap_or(Rgba::TRANSPARENT)
}

/// Cor `i` de [`swatches`], repetindo a lista.
pub(super) fn pick(swatches: &[Rgba], i: usize) -> Rgba {
    swatches
        .get(i % swatches.len().max(1))
        .copied()
        .unwrap_or(Rgba::TRANSPARENT)
}

/// Contorno do item `index` com a caixa `(x, y, w, h)` (a forma do tema, como o menu a
/// desenha), crescido `grow` px de cada lado.
pub(super) fn item_outline(
    theme: &Theme,
    index: usize,
    center: (f32, f32),
    size: (f32, f32),
    grow: f32,
) -> Option<Path> {
    let shape = match theme.item.shape.get(index).copied() {
        None | Some(ItemShape::None) => ItemShape::Rounded,
        Some(s) => s,
    };
    // Px físicos por px do tema, já com o crescimento do foco.
    let k = size.0 / theme.item.size.max(1.0);
    let (w, h) = (size.0 + 2.0 * grow, size.1 + 2.0 * grow);
    let bbox = (center.0 - w / 2.0, center.1 - h / 2.0, w, h);
    let radius = theme.item.radius * k + grow;
    let step = if theme.item.border_width > 0.0 {
        theme.item.border_width * k
    } else {
        4.0 * k
    };
    shape_path(shape, bbox, radius, step, index)
}

/// A faixa entre `inner` e `outer` (para a regra par-ímpar): coroa ou, no tema com painel,
/// moldura quadrada com os cantos do painel.
pub(super) fn band_path(ctx: &BackdropCtx, inner: f32, outer: f32) -> Option<Path> {
    let (cx, cy) = ctx.center;
    let mut pb = PathBuilder::new();
    if ctx.panel {
        let radius = (ctx.theme.ring.radius + RING_MARGIN) * ctx.scale;
        for r in [outer, inner] {
            if let Some(p) = rounded_rect(cx - r, cy - r, 2.0 * r, 2.0 * r, radius.min(r)) {
                pb.push_path(&p);
            }
        }
    } else {
        pb.push_circle(cx, cy, outer);
        if inner > 0.0 {
            pb.push_circle(cx, cy, inner);
        }
    }
    pb.finish()
}

/// O disco (ou o painel) de raio `r`.
pub(super) fn plate_path(ctx: &BackdropCtx, r: f32) -> Option<Path> {
    let (cx, cy) = ctx.center;
    if ctx.panel {
        let radius = (ctx.theme.ring.radius + RING_MARGIN) * ctx.scale;
        rounded_rect(cx - r, cy - r, 2.0 * r, 2.0 * r, radius.min(r))
    } else {
        PathBuilder::from_circle(cx, cy, r)
    }
}

/// Forma de um item crescida `e` px para todos os lados: a pílula arredondada ou, no visual
/// original, a fatia.
pub(super) fn item_shape(ctx: &BackdropCtx, item: &ItemGeom, e: f32) -> Option<Path> {
    if ctx.theme.ring.style == RingStyle::Slices {
        let half = step(ctx) / 2.0;
        let grow = e / ctx.outer.max(1.0);
        wedge(
            ctx.center.0,
            ctx.center.1,
            (ctx.inner - e).max(0.0),
            ctx.outer + e,
            item.angle - half - grow,
            item.angle + half + grow,
        )
    } else {
        let (w, h) = (item.size.0 + 2.0 * e, item.size.1 + 2.0 * e);
        let (x, y) = (item.center.0 - w / 2.0, item.center.1 - h / 2.0);
        rounded_rect(x, y, w, h, w.min(h) / 2.0)
    }
}

/// As formas de todos os itens, crescidas `e` px, num caminho só.
pub(super) fn items_path(ctx: &BackdropCtx, e: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for item in ctx.items {
        if let Some(p) = item_shape(ctx, item, e) {
            pb.push_path(&p);
        }
    }
    pb.finish()
}

/// Cor do fundo do tema; no tema sem fundo, a da superfície (a cor das pílulas).
pub(super) fn plate_color(ctx: &BackdropCtx) -> Rgba {
    let c = ctx.theme.backdrop.color;
    if c.is_transparent() {
        ctx.theme.palette.surface
    } else {
        c
    }
}

/// `c` com a opacidade multiplicada por `k`.
pub(super) fn tone(c: Rgba, k: f32) -> Rgba {
    let a = (f32::from(c.a) * k.clamp(0.0, 1.0)).round() as u8;
    Rgba::new(c.r, c.g, c.b, a)
}

/// `c` puxada para o branco em `k` (0 a 1), com a mesma opacidade.
pub(super) fn lighten(c: Rgba, k: f32) -> Rgba {
    Rgba {
        a: c.a,
        ..mix(c, WHITE, k)
    }
}

/// Como [`crate::skin::fill`], com a regra par-ímpar (furos).
pub(super) fn fill_even_odd(
    pix: &mut PixmapMut,
    path: &Path,
    c: Rgba,
    alpha: f32,
    transform: Transform,
) {
    if c.is_transparent() || alpha <= 0.0 {
        return;
    }
    pix.fill_path(path, &paint(c, alpha), FillRule::EvenOdd, transform, None);
}

/// Brilho: o mesmo traço várias vezes, cada vez mais largo e mais fraco (`(largura, opacidade)`
/// do mais largo ao mais fino). Quem chama deixa o caminho longe o bastante da borda do tile.
pub(super) fn glow(
    pix: &mut PixmapMut,
    path: &Path,
    c: Rgba,
    alpha: f32,
    layers: &[(f32, f32)],
    transform: Transform,
) {
    for &(width, a) in layers {
        stroke(pix, path, c, alpha * a, width, Line::ROUND_ENDS, transform);
    }
}

/// Preenche `path` com um degradê de `stops` (posição, cor) entre `from` e `to`.
pub(super) fn fill_linear(
    pix: &mut PixmapMut,
    path: &Path,
    (from, to): ((f32, f32), (f32, f32)),
    stops: &[(f32, Rgba)],
    alpha: f32,
    transform: Transform,
) {
    let stops = gradient_stops(stops, alpha);
    let shader = LinearGradient::new(
        Point::from_xy(from.0, from.1),
        Point::from_xy(to.0, to.1),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    );
    fill_shader(pix, path, shader, FillRule::Winding, transform);
}

/// Preenche `path` com um degradê circular de `stops` em volta de `focus`, até `radius`.
pub(super) fn fill_radial(
    pix: &mut PixmapMut,
    path: &Path,
    focus: (f32, f32),
    radius: f32,
    stops: &[(f32, Rgba)],
    alpha: f32,
    transform: Transform,
) {
    let stops = gradient_stops(stops, alpha);
    let p = Point::from_xy(focus.0, focus.1);
    let shader = RadialGradient::new(p, p, radius, stops, SpreadMode::Pad, Transform::identity());
    fill_shader(pix, path, shader, FillRule::Winding, transform);
}

/// Como [`fill_radial`], com a regra par-ímpar (a faixa do anel), centrado em `center`.
pub(super) fn fill_radial_even_odd(
    pix: &mut PixmapMut,
    path: &Path,
    (center, radius): ((f32, f32), f32),
    stops: &[(f32, Rgba)],
    alpha: f32,
    transform: Transform,
) {
    let stops = gradient_stops(stops, alpha);
    let p = Point::from_xy(center.0, center.1);
    let shader = RadialGradient::new(p, p, radius, stops, SpreadMode::Pad, Transform::identity());
    fill_shader(pix, path, shader, FillRule::EvenOdd, transform);
}

fn gradient_stops(stops: &[(f32, Rgba)], alpha: f32) -> Vec<GradientStop> {
    stops
        .iter()
        .map(|&(pos, c)| {
            let c = tone(c, alpha);
            GradientStop::new(pos, Color::from_rgba8(c.r, c.g, c.b, c.a))
        })
        .collect()
}

fn fill_shader(
    pix: &mut PixmapMut,
    path: &Path,
    shader: Option<Shader>,
    rule: FillRule,
    transform: Transform,
) {
    let Some(shader) = shader else {
        return;
    };
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Paint::default()
    };
    pix.fill_path(path, &paint, rule, transform, None);
}

/// Texto curto centrado em `(x, y)` (antes de `transform`), na fonte dos selos do tema. O
/// texto não gira: só acompanha o deslocamento e a escala de `transform`.
#[allow(clippy::too_many_arguments)] // Texto, posição, tamanho, cor e opacidade são independentes.
pub(super) fn label(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    text: &str,
    (x, y): (f32, f32),
    size: f32,
    c: Rgba,
    alpha: f32,
    transform: Transform,
) {
    let Some(face) = ctx.face else {
        return;
    };
    let k = (transform.sx * transform.sy - transform.kx * transform.ky)
        .abs()
        .sqrt();
    if k < 0.05 || c.is_transparent() {
        return;
    }
    let mut at = [Point::from_xy(x, y)];
    transform.map_points(&mut at);
    let size = size * k;
    let w = text_width(face, text, size);
    let a = f32::from(c.a) / 255.0 * alpha;
    blit_line(
        pix,
        face,
        text,
        at[0].x - w / 2.0,
        at[0].y + 0.35 * size,
        size,
        c.rgb(),
        a,
    );
}

/// Compõe `layer` (pré-multiplicada, de `(0, 0)` a `(largura, altura)` no espaço de `t`)
/// sobre `pix`, com a opacidade `alpha`, amostrando o pixel mais próximo. Bem mais barato que
/// `draw_pixmap`, que passa pelo pipeline de padrão do tiny-skia: serve para camadas suaves
/// (sombras), onde o filtro não aparece. Em translação inteira, é cópia exata.
pub(super) fn over_layer(pix: &mut PixmapMut, layer: &Pixmap, t: Transform, alpha: f32) {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    let Some(inv) = t.invert() else {
        return;
    };
    if a == 0 {
        return;
    }
    let (lw, lh) = (layer.width() as f32, layer.height() as f32);
    let mut corners = [
        Point::from_xy(0.0, 0.0),
        Point::from_xy(lw, 0.0),
        Point::from_xy(0.0, lh),
        Point::from_xy(lw, lh),
    ];
    t.map_points(&mut corners);
    let (pw, ph) = (pix.width() as usize, pix.height() as usize);
    let span = |v: [f32; 4], max: usize| {
        let lo = v
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min)
            .floor()
            .max(0.0) as usize;
        let hi = v
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max)
            .ceil()
            .max(0.0) as usize;
        (lo.min(max), hi.min(max))
    };
    let (x0, x1) = span(corners.map(|p| p.x), pw);
    let (y0, y1) = span(corners.map(|p| p.y), ph);
    let (src, stride) = (layer.data(), layer.width() as usize);
    let dst = pix.data_mut();
    let source = |c: &[u8]| -> Option<[u8; 4]> {
        let &[r, g, b, al] = c else {
            return None;
        };
        let scale = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
        match (al, a) {
            (0, _) => None,
            (_, 255) => Some([r, g, b, al]),
            _ => Some([scale(r), scale(g), scale(b), scale(al)]),
        }
    };
    if inv.kx == 0.0 && inv.ky == 0.0 && inv.sx == 1.0 && inv.sy == 1.0 {
        // Só translação: cada linha da origem é um trecho contínuo da linha de destino.
        let dx = (0.5 - t.tx).floor() as isize;
        let dy = (0.5 - t.ty).floor() as isize;
        let (lw_us, lh_us) = (layer.width() as isize, layer.height() as isize);
        let cx0 = (x0 as isize).max(-dx);
        let cx1 = (x1 as isize).min(lw_us - dx);
        if cx0 >= cx1 {
            return;
        }
        for y in y0..y1 {
            let sy = y as isize + dy;
            if !(0..lh_us).contains(&sy) {
                continue;
            }
            let (s0, d0) = (
                (sy as usize * stride + (cx0 + dx) as usize) * 4,
                (y * pw + cx0 as usize) * 4,
            );
            let len = (cx1 - cx0) as usize * 4;
            if let (Some(s), Some(d)) = (src.get(s0..s0 + len), dst.get_mut(d0..d0 + len)) {
                crate::motion::over_span(d, s, a);
            }
        }
        return;
    }
    if inv.kx == 0.0 && inv.ky == 0.0 {
        // Sem giro: a coluna de origem só depende de x, e a linha, de y.
        let cols: Vec<Option<usize>> = (x0..x1)
            .map(|x| {
                let sx = inv.sx * (x as f32 + 0.5) + inv.tx;
                (0.0..lw).contains(&sx).then_some(sx as usize)
            })
            .collect();
        for y in y0..y1 {
            let sy = inv.sy * (y as f32 + 0.5) + inv.ty;
            if !(0.0..lh).contains(&sy) {
                continue;
            }
            let row = sy as usize * stride;
            let line = y * pw;
            for (x, col) in (x0..x1).zip(&cols) {
                let Some(col) = col else {
                    continue;
                };
                let i = (row + col) * 4;
                let (Some(s), Some(d)) = (
                    src.get(i..i + 4).and_then(source),
                    dst.get_mut((line + x) * 4..(line + x) * 4 + 4),
                ) else {
                    continue;
                };
                crate::motion::over(d, s);
            }
        }
        return;
    }
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let sx = inv.sx * px + inv.kx * py + inv.tx;
            let sy = inv.ky * px + inv.sy * py + inv.ty;
            if !(0.0..lw).contains(&sx) || !(0.0..lh).contains(&sy) {
                continue;
            }
            let i = (sy as usize * stride + sx as usize) * 4;
            let j = (y * pw + x) * 4;
            if let (Some(s), Some(d)) = (src.get(i..i + 4).and_then(source), dst.get_mut(j..j + 4))
            {
                crate::motion::over(d, s);
            }
        }
    }
}

/// Meia largura máxima de um rótulo, em px lógicos, dentro do item e embaixo dele: o fundo não
/// sabe o texto, e o menu corta o rótulo em 150 e 110 px (`Skin::draw_item`).
const LABEL_HALF_W_INSIDE: f32 = 75.0;
const LABEL_HALF_W_BELOW: f32 = 55.0;

/// Caixa aproximada `(x0, y0, x1, y1)` do rótulo do item, em px físicos, para os enfeites a
/// evitarem. `None` no tema sem rótulo.
pub(super) fn label_box(ctx: &BackdropCtx, item: &ItemGeom) -> Option<(f32, f32, f32, f32)> {
    use toolbox_core::theme::{LabelContent, LabelPosition};
    let label = &ctx.theme.label;
    if label.content == LabelContent::None {
        return None;
    }
    let s = ctx.scale;
    let (x, y) = item.center;
    Some(match label.position {
        LabelPosition::Inside => {
            let (w, h) = (LABEL_HALF_W_INSIDE * s, (label.size * 0.8 + 2.0) * s);
            (x - w, y - h, x + w, y + h)
        }
        LabelPosition::Below => {
            // A linha de base fica 14 px abaixo do item (`Skin::draw_item`).
            let (w, top) = (LABEL_HALF_W_BELOW * s, y + item.size.1 / 2.0);
            (x - w, top, x + w, top + (label.size + 12.0) * s)
        }
    })
}

/// O ponto `p` cai na caixa de algum rótulo, com `pad` de folga.
pub(super) fn in_label(ctx: &BackdropCtx, (px, py): (f32, f32), pad: f32) -> bool {
    ctx.items.iter().any(|item| {
        label_box(ctx, item).is_some_and(|(x0, y0, x1, y1)| {
            px > x0 - pad && px < x1 + pad && py > y0 - pad && py < y1 + pad
        })
    })
}

/// Os trechos de `points` (uma linha densa) que ficam fora dos rótulos, com `pad` de folga.
pub(super) fn runs_outside_labels(
    ctx: &BackdropCtx,
    points: &[(f32, f32)],
    pad: f32,
) -> Vec<Vec<(f32, f32)>> {
    let mut runs = vec![Vec::new()];
    for &p in points {
        if in_label(ctx, p, pad) {
            if runs.last().is_some_and(|r| !r.is_empty()) {
                runs.push(Vec::new());
            }
        } else if let Some(run) = runs.last_mut() {
            run.push(p);
        }
    }
    runs.retain(|r| r.len() > 1);
    runs
}

/// Pontos a cada ~`gap` px no segmento de `a` a `b`, para cortar a linha nos rótulos.
pub(super) fn dense(a: (f32, f32), b: (f32, f32), gap: f32) -> Vec<(f32, f32)> {
    let n = ((b.0 - a.0).hypot(b.1 - a.1) / gap.max(0.5))
        .ceil()
        .max(1.0) as usize;
    (0..=n)
        .map(|i| {
            let k = i as f32 / n as f32;
            (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
        })
        .collect()
}

/// Primitivas em coordenadas físicas das famílias retrô (Fósforo, Arcade e Bege).
/// O modo pixel arredonda cada vértice e desliga o antisserrilhado geométrico.
pub(super) struct Ink<'a, 'b> {
    pub pix: &'a mut PixmapMut<'b>,
    pub ctx: &'a BackdropCtx<'a>,
    pub transform: Transform,
    pub pixel: bool,
}
impl Ink<'_, '_> {
    pub fn rect(&mut self, box_: (f32, f32, f32, f32), color: Rgba, alpha: f32) {
        let (x, y, w, h) = box_;
        let snap = |v: f32| if self.pixel { v.round() } else { v };
        if let Some(r) = Rect::from_ltrb(snap(x), snap(y), snap(x + w), snap(y + h)) {
            let mut p = paint(color, alpha * self.ctx.alpha);
            p.anti_alias = !self.pixel;
            self.pix.fill_rect(r, &p, self.transform, None);
        }
    }
    pub fn line(&mut self, points: &[(f32, f32)], width: f32, color: Rgba, alpha: f32) {
        let mut pb = PathBuilder::new();
        for (i, &(x, y)) in points.iter().enumerate() {
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if let Some(p) = pb.finish() {
            self.pix.stroke_path(
                &p,
                &paint(color, alpha * self.ctx.alpha),
                &Stroke {
                    width,
                    ..Stroke::default()
                },
                self.transform,
                None,
            );
        }
    }
    pub fn circle(&mut self, center: (f32, f32), radius: f32, width: f32, color: Rgba, alpha: f32) {
        if let Some(p) = PathBuilder::from_circle(center.0, center.1, radius) {
            if width == 0.0 {
                fill(self.pix, &p, color, alpha * self.ctx.alpha, self.transform);
            } else {
                self.pix.stroke_path(
                    &p,
                    &paint(color, alpha * self.ctx.alpha),
                    &Stroke {
                        width,
                        ..Stroke::default()
                    },
                    self.transform,
                    None,
                );
            }
        }
    }
    /// Texto alinhado à esquerda em `at` (a linha de base), na cor `color`, com a fonte do
    /// fundo (`ctx.face`, a que o menu já tem carregada).
    pub fn text(&mut self, text: &str, at: (f32, f32), size: f32, color: Rgba, alpha: f32) {
        // Direto no tile, no ponto levado pela transformação e na escala dela: sem um pixmap
        // do tamanho do tile por texto, o que pesaria no desenho por pílula, a cada quadro.
        // O texto não gira (as transformações do menu só movem e escalam).
        let Some(face) = self.ctx.face else {
            return;
        };
        let t = self.transform;
        let k = (t.sx * t.sy - t.kx * t.ky).abs().sqrt();
        if k < 0.05 {
            return;
        }
        let mut p = [tiny_skia::Point::from_xy(at.0, at.1)];
        t.map_points(&mut p);
        blit_line(
            self.pix,
            face,
            text,
            p[0].x,
            p[0].y,
            size * k,
            color.rgb(),
            f32::from(color.a) / 255.0 * alpha * self.ctx.alpha,
        );
    }
    /// Largura do texto na fonte do fundo (0 sem fonte).
    pub fn text_width(&self, text: &str, size: f32) -> f32 {
        self.ctx.face.map_or(0.0, |f| text_width(f, text, size))
    }
    pub fn polar(&self, radius: f32, angle: f32) -> (f32, f32) {
        (
            self.ctx.center.0 + radius * angle.cos(),
            self.ctx.center.1 + radius * angle.sin(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_layer_compoe_como_o_pixel_a_pixel() {
        // Uma camada com degradê de alfa (pré-multiplicada) sobre um fundo colorido.
        let mut layer = Pixmap::new(40, 30).expect("camada");
        for (i, px) in layer
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            let a = ((i * 7) % 256) as u8;
            *px = [a / 3, a / 2, a, a];
        }
        let base = |pix: &mut Pixmap| {
            for (i, px) in pix.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *px = [(i % 200) as u8, 90, 40, 255];
            }
        };
        let rotate = Transform::from_rotate(30.0).post_translate(60.0, 10.0);
        for (t, alpha) in [
            (Transform::from_translate(10.0, 12.6), 1.0),
            (Transform::from_translate(-5.3, 50.0), 0.5),
            (Transform::from_row(1.2, 0.0, 0.0, 0.9, 20.0, 15.0), 1.0),
            (rotate, 0.8),
        ] {
            let (mut got, mut want) = (
                Pixmap::new(90, 80).expect("p"),
                Pixmap::new(90, 80).expect("p"),
            );
            base(&mut got);
            base(&mut want);
            over_layer(&mut got.as_mut(), &layer, t, alpha);
            // A referência: cada pixel do destino busca o mais próximo da camada.
            let inv = t.invert().expect("inversível");
            let a = (alpha * 255.0_f32).round() as u32;
            let w = want.width() as usize;
            for (i, d) in want
                .data_mut()
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .enumerate()
            {
                let (px, py) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let sx = inv.sx * px + inv.kx * py + inv.tx;
                let sy = inv.ky * px + inv.sy * py + inv.ty;
                if !(0.0..40.0).contains(&sx) || !(0.0..30.0).contains(&sy) {
                    continue;
                }
                let j = (sy as usize * 40 + sx as usize) * 4;
                let s =
                    [0, 1, 2, 3].map(|k| ((u32::from(layer.data()[j + k]) * a + 127) / 255) as u8);
                crate::motion::over(d, s);
            }
            let worst = got
                .data()
                .iter()
                .zip(want.data())
                .map(|(g, w)| g.abs_diff(*w))
                .max();
            assert!(worst.is_some_and(|d| d <= 1), "{t:?}: {worst:?}");
        }
    }

    #[test]
    fn hue_shift_keeps_grey_and_turns_colors() {
        let grey = Rgba::new(120, 120, 120, 255);
        assert_eq!(hue_shift(grey, 90.0), grey);
        let red = Rgba::new(255, 0, 0, 255);
        assert_eq!(hue_shift(red, 120.0), Rgba::new(0, 255, 0, 255));
        assert_eq!(hue_shift(red, 360.0), red);
    }

    #[test]
    fn noise_is_stable_and_in_range() {
        for i in 0..200 {
            let v = noise(i, 7);
            assert!((0.0..1.0).contains(&v));
            assert_eq!(v, noise(i, 7));
        }
        assert_ne!(noise(1, 1), noise(1, 2));
    }
}
