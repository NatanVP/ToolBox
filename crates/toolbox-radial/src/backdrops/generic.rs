//! Versões A genéricas dos três modos: valem para qualquer tema e são o que uma família sem
//! desenho próprio mostra.
//!
//! - Disco A: o fundo da Fase 5, disco (ou quadrado, sob o painel) na cor `backdrop.color`
//!   com a textura recortada nele.
//! - Anel A: a faixa de `inner − 8` a `outer + 8` px lógicos, na mesma cor e textura; no tema
//!   com painel, uma moldura quadrada com o mesmo recorte.
//! - Pílulas A: sem fundo, só uma sombra suave atrás de cada pílula.

use tiny_skia::{PathBuilder, PixmapMut, Rect, Transform};
use toolbox_core::theme::{BackdropMode, BackdropPattern};

use super::shapes::{BLACK, band_path, fill_even_odd, items_path};
use super::{BackdropCtx, RING_MARGIN, ring_band};
use crate::skin::{CANVAS_K, PushPolygon, fill, rounded_rect};

/// Sombra das pílulas: deslocamento para baixo, camadas (quanto cada uma passa da pílula, em
/// px lógicos) e opacidade de cada camada. As camadas somadas dão a borda suave.
const SHADOW_DROP: f32 = 3.0;
const SHADOW_SPREAD: [f32; 3] = [1.5, 3.5, 5.5];
const SHADOW_ALPHA: f32 = 0.12;

/// `true` se algo foi desenhado.
pub(super) fn draw(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    transform: Transform,
) -> bool {
    match mode {
        BackdropMode::Disco => disco(pix, ctx, transform),
        BackdropMode::Anel => anel(pix, ctx, transform),
        BackdropMode::Pilulas => pilulas(pix, ctx, transform),
    }
}

/// O tema tem fundo: cor ou textura visíveis.
fn has_plate(ctx: &BackdropCtx) -> bool {
    let t = &ctx.theme.backdrop;
    !t.color.is_transparent() || !t.pattern_color.is_transparent()
}

/// Faixa onde a textura vai: até `outer`, fora de `inner` (se houver); em círculo ou, com
/// `square`, em quadrado.
#[derive(Debug, Clone, Copy)]
struct Band {
    outer: f32,
    inner: Option<f32>,
    square: bool,
}

impl Band {
    /// Meia largura de uma linha da textura a `d` do centro: um trecho de `±outer`, ou dois,
    /// quando a linha cruza o furo (`(início, fim)` de cada um, relativos ao centro).
    fn spans(&self, d: f32) -> [Option<(f32, f32)>; 2] {
        let half = |r: f32| {
            if self.square {
                r
            } else {
                (r * r - d * d).max(0.0).sqrt()
            }
        };
        let out = half(self.outer);
        match self.inner.filter(|r| d.abs() < *r) {
            Some(r) => {
                let hole = half(r);
                [Some((-out, -hole)), Some((hole, out))]
            }
            None => [Some((-out, out)), None],
        }
    }
}

/// Textura do tema recortada em `band`, na cor `pattern_color`.
fn pattern(pix: &mut PixmapMut, ctx: &BackdropCtx, band: Band, transform: Transform) {
    let tokens = &ctx.theme.backdrop;
    if tokens.pattern_color.is_transparent() {
        return;
    }
    let (cx, cy) = ctx.center;
    let s = ctx.scale;
    let r = band.outer;
    let mut pb = PathBuilder::new();
    match tokens.pattern {
        BackdropPattern::None => return,
        BackdropPattern::Scanlines | BackdropPattern::Grid => {
            let grid = tokens.pattern == BackdropPattern::Grid;
            let gap = if grid { 16.0 * s } else { 4.0 * s };
            let line = s.max(1.0);
            let mut d = -r + gap;
            while d < r {
                for (a, b) in band.spans(d).into_iter().flatten() {
                    if let Some(rect) = Rect::from_xywh(cx + a, cy + d, b - a, line) {
                        pb.push_rect(rect);
                    }
                    if grid && let Some(rect) = Rect::from_xywh(cx + d, cy + a, line, b - a) {
                        pb.push_rect(rect);
                    }
                }
                d += gap;
            }
        }
        BackdropPattern::Confetti => {
            // Pedaços soltos do canvas, nas mesmas posições relativas ao centro.
            for (x, y) in [
                (-180.0, -140.0),
                (170.0, -100.0),
                (-160.0, 170.0),
                (200.0, 120.0),
                (0.0, -240.0),
                (-230.0, 20.0),
            ] {
                let (px, py) = (cx + x * CANVAS_K * s, cy + y * CANVAS_K * s);
                let dist = (px - cx).hypot(py - cy);
                if dist > r - 8.0 * s || band.inner.is_some_and(|i| dist < i + 8.0 * s) {
                    continue;
                }
                let half = 4.0 * s;
                pb.push_polygon(&[
                    (px, py - half * 1.4),
                    (px + half * 1.4, py),
                    (px, py + half * 1.4),
                    (px - half * 1.4, py),
                ]);
            }
        }
    }
    if let Some(path) = pb.finish() {
        fill(pix, &path, tokens.pattern_color, ctx.alpha, transform);
    }
}

/// Disco A: o fundo da Fase 5, pixel a pixel.
fn disco(pix: &mut PixmapMut, ctx: &BackdropCtx, transform: Transform) -> bool {
    if !has_plate(ctx) {
        return false;
    }
    let (cx, cy) = ctx.center;
    let r = ctx.plate;
    let shape = if ctx.panel {
        let radius = (ctx.theme.ring.radius + RING_MARGIN) * ctx.scale;
        rounded_rect(cx - r, cy - r, 2.0 * r, 2.0 * r, radius)
    } else {
        PathBuilder::from_circle(cx, cy, r)
    };
    if let Some(shape) = &shape {
        fill(pix, shape, ctx.theme.backdrop.color, ctx.alpha, transform);
    }
    let band = Band {
        outer: r,
        inner: None,
        square: false,
    };
    pattern(pix, ctx, band, transform);
    true
}

/// Anel A: a faixa na cor e na textura do fundo; centro e borda transparentes.
fn anel(pix: &mut PixmapMut, ctx: &BackdropCtx, transform: Transform) -> bool {
    if !has_plate(ctx) {
        return false;
    }
    let (inner, outer) = ring_band(ctx);
    if let Some(path) = band_path(ctx, inner, outer) {
        fill_even_odd(pix, &path, ctx.theme.backdrop.color, ctx.alpha, transform);
    }
    let band = Band {
        outer,
        inner: (inner > 0.0).then_some(inner),
        square: ctx.panel,
    };
    pattern(pix, ctx, band, transform);
    true
}

/// Pílulas A: sem fundo, só uma sombra suave atrás de cada pílula (no visual original, atrás
/// de cada fatia).
fn pilulas(pix: &mut PixmapMut, ctx: &BackdropCtx, transform: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let drop = transform.pre_translate(0.0, SHADOW_DROP * ctx.scale);
    for spread in SHADOW_SPREAD {
        if let Some(path) = items_path(ctx, spread * ctx.scale) {
            // Cada camada de uma vez: pílulas vizinhas não escurecem a sombra uma da outra.
            fill(pix, &path, BLACK, SHADOW_ALPHA * ctx.alpha, drop);
        }
    }
    true
}

/// Sombra de uma só pílula (o menu a desenha junto da pílula, com o movimento dela): as
/// mesmas camadas de [`pilulas`].
pub(super) fn pill_shadow(
    pix: &mut PixmapMut,
    center: (f32, f32),
    size: (f32, f32),
    scale: f32,
    alpha: f32,
    transform: Transform,
) {
    let drop = transform.pre_translate(0.0, SHADOW_DROP * scale);
    for spread in SHADOW_SPREAD {
        let e = spread * scale;
        let (w, h) = (size.0 + 2.0 * e, size.1 + 2.0 * e);
        let (x, y) = (center.0 - w / 2.0, center.1 - h / 2.0);
        if let Some(p) = rounded_rect(x, y, w, h, w.min(h) / 2.0) {
            fill(pix, &p, BLACK, SHADOW_ALPHA * alpha, drop);
        }
    }
}
