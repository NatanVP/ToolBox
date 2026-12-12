//! Fundos da família Noturno: minimalista escuro, com o roxo do destaque usado com economia.
//!
//! - Disco: A o de hoje · B luz radial sutil vinda do topo · C borda roxa luminosa fina ·
//!   D grade de pontos esparsa.
//! - Anel: A anel fino de 1 px · B anel duplo fino · C anel com brilho roxo difuso · D um arco
//!   fino por item, com vãos.
//! - Pílulas: A sombra difusa · B linha circular finíssima · C halo roxo só na pílula em foco
//!   ([`draw_focus`]) · D pontos minúsculos nos vãos.

use tiny_skia::{PathBuilder, PixmapMut, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, RingStyle, VariantLetter};

use super::shapes::{
    BLACK, Line, WHITE, band_path, fill_even_odd, fill_radial, fill_radial_even_odd, glow,
    item_radius, item_shape, items_path, lighten, plate_color, plate_path, step, stroke, tone,
};
use super::{BackdropCtx, PillBox, each_pill, ring_band};
use crate::skin::{arc, fill};

pub(super) fn draw(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    t: Transform,
) -> bool {
    use BackdropMode::{Anel, Disco, Pilulas};
    use VariantLetter::{A, B, C, D};
    match (mode, letter) {
        (Disco, B) => top_light(pix, ctx, t),
        (Disco, C) => violet_edge(pix, ctx, t),
        (Disco, D) => sparse_dots(pix, ctx, t),
        (Anel, A) => single_line(pix, ctx, t),
        (Anel, B) => double_line(pix, ctx, t),
        (Anel, C) => violet_haze(pix, ctx, t),
        (Anel, D) => item_arcs(pix, ctx, t),
        (Pilulas, A) => diffuse_shadow(pix, ctx, t),
        (Pilulas, B) => thin_circle(pix, ctx, t),
        (Pilulas, C) => each_pill(ctx, |pill| focus_base(pix, ctx, pill, t)),
        (Pilulas, D) => gap_dots(pix, ctx, t),
        (Disco, A) => false,
    }
}

/// O que vai atrás da pílula `pill` nas versões por pílula ([`super::per_pill`]); `false`
/// cai na sombra genérica.
pub(super) fn draw_pill(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    pill: PillBox,
    t: Transform,
) -> bool {
    use VariantLetter::{A, C};
    match (mode, letter) {
        (BackdropMode::Pilulas, A) => diffuse_one(pix, ctx, pill, t),
        (BackdropMode::Pilulas, C) => focus_base(pix, ctx, pill, t),
        _ => return false,
    }
    true
}

/// Só a pílula em foco ganha desenho por quadro: o halo de Pílulas C.
pub(super) fn follows_focus(mode: BackdropMode, letter: VariantLetter) -> bool {
    (mode, letter) == (BackdropMode::Pilulas, VariantLetter::C)
}

/// Halo roxo atrás da pílula em foco (Pílulas C), na medida dela em foco (crescida e subida).
pub(super) fn draw_focus(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    focused: Option<PillBox>,
    t: Transform,
) {
    if !follows_focus(mode, letter) {
        return;
    }
    let Some(pill) = focused.filter(|p| p.index < ctx.items.len()) else {
        return;
    };
    let item = &pill.geom(ctx);
    let s = ctx.scale;
    let accent = ctx.theme.palette.accent;
    for (spread, a) in [(16.0, 0.08), (11.0, 0.14), (7.0, 0.22), (3.5, 0.34)] {
        if let Some(p) = item_shape(ctx, item, spread * s) {
            fill(pix, &p, accent, ctx.alpha * a, t);
        }
    }
    if let Some(p) = item_shape(ctx, item, 1.0 * s) {
        stroke(
            pix,
            &p,
            lighten(accent, 0.3),
            ctx.alpha * 0.8,
            s,
            Line::ROUND_ENDS,
            t,
        );
    }
}

/// O fio do tema: a borda, clareada só o bastante para aparecer no preto.
fn hairline(ctx: &BackdropCtx) -> Rgba {
    lighten(ctx.theme.palette.border, 0.1)
}

/// Disco cheio na cor do fundo.
fn base_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    if let Some(p) = plate_path(ctx, ctx.plate) {
        fill(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
}

/// Disco B: uma luz fraca que vem de cima, como um spot sobre a mesa.
fn top_light(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    base_disc(pix, ctx, t);
    let (cx, cy) = ctx.center;
    let r = ctx.plate;
    if let Some(p) = plate_path(ctx, r) {
        let stops = [
            (0.0, tone(WHITE, 0.11)),
            (0.45, tone(WHITE, 0.04)),
            (1.0, tone(WHITE, 0.0)),
        ];
        fill_radial(pix, &p, (cx, cy - r), r * 1.4, &stops, ctx.alpha, t);
    }
    true
}

/// Disco C: borda roxa fina e acesa, por dentro do disco.
fn violet_edge(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    base_disc(pix, ctx, t);
    let s = ctx.scale;
    if let Some(p) = plate_path(ctx, ctx.plate - 5.0 * s) {
        let layers = [(9.0 * s, 0.06), (5.0 * s, 0.12), (2.5 * s, 0.3), (s, 1.0)];
        glow(pix, &p, ctx.theme.palette.accent, ctx.alpha, &layers, t);
    }
    true
}

/// Disco D: grade de pontos esparsa, com um ponto roxo de vez em quando.
fn sparse_dots(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    base_disc(pix, ctx, t);
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let gap = 24.0 * s;
    let limit = ctx.plate - 10.0 * s;
    let n = (limit / gap).floor() as i32;
    let mut grey = PathBuilder::new();
    let mut violet = PathBuilder::new();
    for j in -n..=n {
        for i in -n..=n {
            let (x, y) = (i as f32 * gap, j as f32 * gap);
            if x.hypot(y) > limit {
                continue;
            }
            // Um em cada sete, num desenho fixo, sai roxo.
            let pb = if (i * 3 + j * 5).rem_euclid(7) == 0 {
                &mut violet
            } else {
                &mut grey
            };
            pb.push_circle(cx + x, cy + y, 1.1 * s);
        }
    }
    if let Some(p) = grey.finish() {
        fill(pix, &p, ctx.theme.palette.muted, ctx.alpha * 0.45, t);
    }
    if let Some(p) = violet.finish() {
        fill(pix, &p, ctx.theme.palette.accent, ctx.alpha * 0.9, t);
    }
    true
}

/// Anel A: um anel fino de 1 px por fora das pílulas, e nada mais.
fn single_line(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (_, outer) = ring_band(ctx);
    if let Some(p) = plate_path(ctx, outer - 0.5 * s) {
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    true
}

/// Anel B: dois anéis finos, um de cada lado das pílulas, com a faixa entre eles quase
/// transparente.
fn double_line(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (inner, outer) = ring_band(ctx);
    if let Some(p) = band_path(ctx, inner, outer) {
        fill_even_odd(pix, &p, plate_color(ctx), ctx.alpha * 0.45, t);
    }
    if let Some(p) = band_path(ctx, inner + 0.5 * s, outer - 0.5 * s) {
        let c = lighten(ctx.theme.palette.muted, 0.3);
        stroke(pix, &p, c, ctx.alpha * 0.8, s, Line::ROUND_ENDS, t);
    }
    true
}

/// Anel C: a faixa escura com um brilho roxo difuso no meio, como neon atrás de vidro fosco.
fn violet_haze(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let (inner, outer) = ring_band(ctx);
    if let Some(p) = band_path(ctx, inner, outer) {
        fill_even_odd(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
    // O brilho é um degradê circular: some nas duas bordas e acende no meio da faixa.
    if let Some(p) = band_path(ctx, inner, outer) {
        let accent = ctx.theme.palette.accent;
        let at = |r: f32| (r / outer).clamp(0.0, 1.0);
        let mid = (inner + outer) / 2.0;
        let stops = [
            (at(inner), tone(accent, 0.0)),
            (at(mid - (outer - inner) * 0.25), tone(accent, 0.22)),
            (at(mid), tone(accent, 0.42)),
            (at(mid + (outer - inner) * 0.25), tone(accent, 0.22)),
            (1.0, tone(accent, 0.0)),
        ];
        let paint_ctx = (ctx.center, outer);
        fill_radial_even_odd(pix, &p, paint_ctx, &stops, ctx.alpha, t);
    }
    true
}

/// Anel D: um arco fino por item, por fora das pílulas, com vãos entre eles.
fn item_arcs(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let (inner, outer) = ring_band(ctx);
    let half = step(ctx) / 2.0;
    let gap = 7f32.to_radians();
    let mut arcs = PathBuilder::new();
    for item in ctx.items {
        for r in [outer - 1.5 * s, inner + 1.5 * s] {
            if let Some(p) = arc(cx, cy, r, item.angle - half + gap, item.angle + half - gap) {
                arcs.push_path(&p);
            }
        }
    }
    if let Some(p) = arcs.finish() {
        stroke(
            pix,
            &p,
            ctx.theme.palette.accent,
            ctx.alpha * 0.75,
            1.5 * s,
            Line::ROUND_ENDS,
            t,
        );
    }
    true
}

/// Pílulas A: sombra difusa e larga, sem deslocamento, como se as pílulas flutuassem.
fn diffuse_shadow(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let s = ctx.scale;
    if ctx.theme.ring.style == RingStyle::Slices {
        // As fatias se encostam: a sombra vai no fundo, parada, com a forma delas.
        for spread in DIFFUSE_SPREAD {
            if let Some(p) = items_path(ctx, spread * s) {
                fill(pix, &p, BLACK, ctx.alpha * DIFFUSE_ALPHA, t);
            }
        }
    } else {
        each_pill(ctx, |pill| diffuse_one(pix, ctx, pill, t));
    }
    true
}

/// Camadas da sombra difusa (px lógicos além da pílula) e a opacidade de cada uma.
const DIFFUSE_SPREAD: [f32; 4] = [12.0, 9.0, 6.0, 3.0];
const DIFFUSE_ALPHA: f32 = 0.09;

/// A sombra difusa de uma pílula (Pílulas A), que o menu desenha junto dela, na forma do item
/// do tema (cantos do raio dele, e não um estádio).
fn diffuse_one(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let item = pill.geom(ctx);
    for spread in DIFFUSE_SPREAD {
        if let Some(p) = item_shape(ctx, &item, spread * ctx.scale) {
            fill(pix, &p, BLACK, ctx.alpha * DIFFUSE_ALPHA, t);
        }
    }
}

/// Pílulas B: uma linha circular finíssima por fora das pílulas, com um ponto na direção de
/// cada uma (o anel do próprio tema já passa por dentro delas).
fn thin_circle(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = (ctx.outer + 6.0 * s).min(ctx.max_radius() - 3.0 * s);
    let accent = lighten(ctx.theme.palette.accent, 0.25);
    if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
        stroke(
            pix,
            &p,
            accent,
            ctx.alpha * 0.8,
            0.75 * s,
            Line::ROUND_ENDS,
            t,
        );
    }
    let mut dots = PathBuilder::new();
    for item in ctx.items {
        dots.push_circle(
            cx + r * item.angle.cos(),
            cy + r * item.angle.sin(),
            1.6 * s,
        );
    }
    if let Some(p) = dots.finish() {
        fill(pix, &p, accent, ctx.alpha, t);
    }
    true
}

/// Pílulas C, a base de cada pílula: uma sombra mínima, que vai com ela, para o halo do foco
/// ([`draw_focus`]) não aparecer do nada.
fn focus_base(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    if let Some(p) = item_shape(ctx, &pill.geom(ctx), 3.0 * ctx.scale) {
        fill(pix, &p, ctx.theme.palette.accent, ctx.alpha * 0.05, t);
    }
}

/// Pílulas D: três pontos minúsculos em cada vão, numa fileira que aponta para o centro.
fn gap_dots(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = item_radius(ctx);
    let half = step(ctx) / 2.0;
    let mut dots = PathBuilder::new();
    for item in ctx.items {
        let a = item.angle + half;
        for (dr, size) in [(-9.0, 1.0), (0.0, 1.5), (9.0, 1.0)] {
            let rr = r + dr * s;
            dots.push_circle(cx + rr * a.cos(), cy + rr * a.sin(), size * s);
        }
    }
    if let Some(p) = dots.finish() {
        let c = lighten(ctx.theme.palette.muted, 0.35);
        fill(pix, &p, c, ctx.alpha, t);
    }
    true
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{FRAC_PI_2, TAU};

    use toolbox_core::theme::{BackdropMode, VariantLetter};

    use super::super::family_check::{assert_variants_distinct, menu, skin};
    use crate::skin::ITEM_RADIUS;

    #[test]
    fn noturno_variants_are_distinct() {
        assert_variants_distinct("noturno");
    }

    #[test]
    fn noturno_pilulas_c_halo_follows_the_focus() {
        let s = skin("noturno", BackdropMode::Pilulas, VariantLetter::C);
        // Logo por fora da pílula 2 (à direita, item de 44 px): o halo de 3 a 14 px.
        let a = 2.0 * TAU / 8.0 - FRAC_PI_2;
        let r = ITEM_RADIUS + 22.0 + 6.0;
        let (x, y) = (196.0 + r * a.cos(), 196.0 + r * a.sin());
        let alpha = |p: &tiny_skia::Pixmap| {
            p.pixel(x.round() as u32, y.round() as u32)
                .expect("dentro")
                .alpha()
        };
        // A versão D, sem halo, com o mesmo foco: o item em foco cresce igual nas duas.
        let d = skin("noturno", BackdropMode::Pilulas, VariantLetter::D);
        assert!(
            alpha(&menu(&s, Some(2))) > alpha(&menu(&d, Some(2))),
            "halo na pílula em foco"
        );
        assert_eq!(
            alpha(&menu(&s, Some(5))),
            alpha(&menu(&d, Some(5))),
            "e só nela"
        );
    }
}
