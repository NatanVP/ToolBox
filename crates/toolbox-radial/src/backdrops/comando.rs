//! Fundos da família Comando: paleta de comandos, teclas e atalhos.
//!
//! - Disco: A o de hoje · B vidro escuro com borda de 1 px e brilho no topo · C grade de
//!   pontos · D números de atalho 1–8 por fora das pílulas, como num mostrador.
//! - Anel: A faixa escura lisa com borda de 1 px · B cada pílula sobre uma tecla (keycap) ·
//!   C guia circular tracejada fina · D anel com o número de cada atalho nos vãos.
//! - Pílulas: A cada pílula vira o topo de uma tecla, com a lateral e a sombra · B selo com o
//!   número do atalho · C sombra longa e difusa · D linha-guia circular fina por trás.

use std::cell::RefCell;

use tiny_skia::{PathBuilder, PixmapMut, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, VariantLetter};

use super::shapes::{
    BLACK, Line, WHITE, band_path, fill_even_odd, fill_linear, item_radius, label, lighten,
    over_layer, plate_color, plate_path, step, stroke, tone,
};
use super::{BackdropCtx, ItemGeom, PillBox, each_pill, ring_band};
use crate::skin::{arc, fill, rounded_rect};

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
        (Disco, B) => glass(pix, ctx, t),
        (Disco, C) => dot_grid(pix, ctx, t),
        (Disco, D) => numbered_dial(pix, ctx, t),
        (Anel, A) => hairline_band(pix, ctx, t),
        (Anel, B) => each_pill(ctx, |pill| keycap(pix, ctx, pill, t)),
        (Anel, C) => dashed_guide(pix, ctx, t),
        (Anel, D) => numbered_band(pix, ctx, t),
        (Pilulas, A) => each_pill(ctx, |pill| key_side(pix, ctx, pill, t)),
        (Pilulas, B) => each_pill(ctx, |pill| seal(pix, ctx, pill, t)),
        (Pilulas, C) => each_pill(ctx, |pill| long_shadow(pix, ctx, pill, t)),
        (Pilulas, D) => guide_line(pix, ctx, t),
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
    use BackdropMode::{Anel, Pilulas};
    use VariantLetter::{A, B, C};
    match (mode, letter) {
        (Anel, B) => keycap(pix, ctx, pill, t),
        (Pilulas, A) => key_side(pix, ctx, pill, t),
        (Pilulas, B) => seal(pix, ctx, pill, t),
        (Pilulas, C) => long_shadow(pix, ctx, pill, t),
        _ => return false,
    }
    true
}

/// Fio de 1 px: a borda do tema, clareada para aparecer sobre o fundo escuro.
fn hairline(ctx: &BackdropCtx) -> Rgba {
    lighten(ctx.theme.palette.border, 0.12)
}

/// Retângulo arredondado de lado `w`×`h` centrado em `(x, y)`.
fn key_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    rounded_rect(x - w / 2.0, y - h / 2.0, w, h, r.min(w / 2.0).min(h / 2.0))
}

/// Raio dos cantos das pílulas do tema, em px físicos.
fn corner(ctx: &BackdropCtx) -> f32 {
    ctx.theme.item.radius * ctx.scale
}

/// Disco B: vidro escuro, fio de 1 px, um brilho que desce do topo e o reflexo curvo na
/// borda de cima; embaixo, a borda escurece (o vidro tem espessura).
fn glass(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = ctx.plate;
    let Some(disc) = plate_path(ctx, r) else {
        return false;
    };
    fill(pix, &disc, tone(plate_color(ctx), 0.9), ctx.alpha, t);
    let stops = [(0.0, tone(WHITE, 0.16)), (1.0, tone(WHITE, 0.0))];
    fill_linear(
        pix,
        &disc,
        // Só na faixa de cima, acima das pílulas: a do topo não some no brilho.
        ((cx, cy - r), (cx, cy - r * 0.72)),
        &stops,
        ctx.alpha,
        t,
    );
    if let Some(p) = plate_path(ctx, r - 0.5 * s) {
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    let top = -std::f32::consts::FRAC_PI_2;
    // O reflexo: dois arcos claros na borda de cima, um largo e um fino por dentro.
    for (inset, a, k) in [(1.5, 70f32, 0.55), (4.5, 40f32, 0.25)] {
        let a = a.to_radians();
        if let Some(p) = arc(cx, cy, r - inset * s, top - a, top + a) {
            stroke(pix, &p, WHITE, ctx.alpha * k, s, Line::ROUND_ENDS, t);
        }
    }
    // A espessura: a borda de baixo um pouco mais escura.
    let a = 60f32.to_radians();
    if let Some(p) = arc(cx, cy, r - 2.0 * s, -top - a, -top + a) {
        stroke(
            pix,
            &p,
            BLACK,
            ctx.alpha * 0.45,
            3.0 * s,
            Line::ROUND_ENDS,
            t,
        );
    }
    true
}

/// Disco C: grade de pontos, como o fundo de um editor.
fn dot_grid(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = ctx.plate;
    if let Some(p) = plate_path(ctx, r) {
        fill(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
    let gap = 12.0 * s;
    let limit = r - 7.0 * s;
    let mut dots = PathBuilder::new();
    let n = (limit / gap).floor() as i32;
    for j in -n..=n {
        for i in -n..=n {
            let (x, y) = (i as f32 * gap, j as f32 * gap);
            if x.hypot(y) <= limit {
                dots.push_circle(cx + x, cy + y, 0.9 * s);
            }
        }
    }
    if let Some(p) = dots.finish() {
        fill(pix, &p, ctx.theme.palette.muted, ctx.alpha * 0.35, t);
    }
    if let Some(p) = plate_path(ctx, r - 0.5 * s) {
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    true
}

/// Onde vai o número do item `item` por fora das pílulas, e o tamanho do texto.
fn outside_number(ctx: &BackdropCtx, item: &ItemGeom) -> ((f32, f32), f32) {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = (ctx.outer + ctx.plate) / 2.0 + 1.0 * s;
    let a = item.angle;
    ((cx + r * a.cos(), cy + r * a.sin()), 10.0 * s)
}

/// Disco D: o número do atalho de cada item por fora da pílula, com um tracinho até a borda.
fn numbered_dial(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = ctx.plate;
    if let Some(p) = plate_path(ctx, r) {
        fill(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
    if let Some(p) = plate_path(ctx, r - 0.5 * s) {
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    // Um tracinho na borda entre cada par de números.
    let half = step(ctx) / 2.0;
    let mut ticks = PathBuilder::new();
    for item in ctx.items {
        let a = item.angle + half;
        ticks.move_to(cx + (r - 2.0 * s) * a.cos(), cy + (r - 2.0 * s) * a.sin());
        ticks.line_to(cx + (r - 8.0 * s) * a.cos(), cy + (r - 8.0 * s) * a.sin());
    }
    if let Some(p) = ticks.finish() {
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    for (i, item) in ctx.items.iter().enumerate() {
        let (at, size) = outside_number(ctx, item);
        let text = (i + 1).to_string();
        label(
            pix,
            ctx,
            &text,
            at,
            size,
            ctx.theme.palette.muted,
            ctx.alpha,
            t,
        );
    }
    true
}

/// Anel A: a faixa escura lisa, com um fio de 1 px em cada borda.
fn hairline_band(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (inner, outer) = ring_band(ctx);
    if let Some(p) = band_path(ctx, inner, outer) {
        fill_even_odd(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
    if let Some(p) = band_path(ctx, inner + 0.5 * s, outer - 0.5 * s) {
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    true
}

/// Anel B: cada pílula em cima de uma tecla, com o topo um pouco maior que a pílula e a
/// lateral da tecla aparecendo embaixo.
fn keycap(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let r = corner(ctx) + 4.0 * s;
    // O topo da tecla, mais claro que a pílula, para ela não sumir nele.
    let side = lighten(plate_color(ctx), 0.08);
    let cap = lighten(plate_color(ctx), 0.16);
    let (x, y) = pill.center;
    let (w, h) = (pill.size.0 + 14.0 * s, pill.size.1 + 14.0 * s);
    // Sombra, lateral (o "corpo" da tecla, 4 px abaixo) e o topo com o fio.
    if let Some(p) = key_rect(x, y + 7.0 * s, w, h, r) {
        fill(pix, &p, BLACK, ctx.alpha * 0.35, t);
    }
    if let Some(p) = key_rect(x, y + 4.0 * s, w, h, r) {
        fill(pix, &p, side, ctx.alpha, t);
        let line = Line::ROUND_ENDS;
        stroke(pix, &p, hairline(ctx), ctx.alpha * 0.6, s, line, t);
    }
    if let Some(p) = key_rect(x, y, w, h, r) {
        fill(pix, &p, cap, ctx.alpha, t);
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
}

/// Anel C: guia circular tracejada fina, por dentro e por fora das pílulas, e mais nada.
fn dashed_guide(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (inner, outer) = ring_band(ctx);
    let mut pb = PathBuilder::new();
    for r in [inner + 0.5 * s, outer - 0.5 * s] {
        if let Some(p) = plate_path(ctx, r) {
            pb.push_path(&p);
        }
    }
    if let Some(p) = pb.finish() {
        let dash = [6.0 * s, 5.0 * s];
        stroke(
            pix,
            &p,
            ctx.theme.palette.muted,
            ctx.alpha * 0.7,
            s,
            Line::dashed(&dash),
            t,
        );
    }
    // O traço do meio, ainda mais fraco: a guia em que as pílulas correm.
    if let Some(p) = plate_path(ctx, item_radius(ctx)) {
        let dash = [2.0 * s, 6.0 * s];
        stroke(
            pix,
            &p,
            ctx.theme.palette.muted,
            ctx.alpha * 0.4,
            s,
            Line::dashed(&dash),
            t,
        );
    }
    true
}

/// Anel D: a faixa com o número de cada atalho no vão depois da pílula, na borda de fora da
/// faixa, onde o vão entre as pílulas é mais largo.
fn numbered_band(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    hairline_band(pix, ctx, t);
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let (_, outer) = ring_band(ctx);
    let r = outer - 9.0 * s;
    let half = step(ctx) / 2.0;
    let accent = ctx.theme.palette.accent;
    for (i, item) in ctx.items.iter().enumerate() {
        let a = item.angle + half;
        let at = (cx + r * a.cos(), cy + r * a.sin());
        // Uma tampinha atrás do número, como a tecla de atalho.
        if let Some(p) = key_rect(at.0, at.1, 14.0 * s, 14.0 * s, 3.0 * s) {
            fill(pix, &p, ctx.theme.palette.border, ctx.alpha, t);
        }
        let text = (i + 1).to_string();
        label(pix, ctx, &text, at, 10.0 * s, accent, ctx.alpha, t);
    }
    true
}

/// Pílulas A: a lateral e a sombra da tecla de uma pílula.
fn key_side(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let ((x, y), (w, h)) = (pill.center, pill.size);
    let r = ctx.theme.item.radius * s;
    // A sombra cai até 8 px abaixo da pílula: fica colada nela durante a animação.
    for (dy, spread, a) in [(7.0, 3.0, 0.12), (6.0, 1.5, 0.2)] {
        let (w, h) = (w + spread * s, h + spread * s);
        if let Some(p) = key_rect(x, y + dy * s, w, h, r + spread * s) {
            fill(pix, &p, BLACK, ctx.alpha * a, t);
        }
    }
    if let Some(p) = key_rect(x, y + 4.0 * s, w, h, r) {
        fill(
            pix,
            &p,
            lighten(ctx.theme.palette.border, 0.05),
            ctx.alpha,
            t,
        );
    }
}

/// Pílulas B: um selo com o número do atalho por fora de cada pílula.
fn seal(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let accent = ctx.theme.palette.accent;
    let item = pill.geom(ctx);
    let a = item.angle;
    // Até onde a pílula (uma caixa) chega na direção do selo: nas diagonais, o canto.
    let edge = a.cos().abs() * item.size.0 / 2.0 + a.sin().abs() * item.size.1 / 2.0;
    let reach = edge + 9.0 * s;
    let r = (item.center.0 - cx).hypot(item.center.1 - cy) + reach;
    let at = (cx + r * a.cos(), cy + r * a.sin());
    // Uma haste curta liga o selo à pílula.
    let mut pb = PathBuilder::new();
    let r0 = r - reach + edge;
    pb.move_to(cx + r0 * a.cos(), cy + r0 * a.sin());
    pb.line_to(at.0, at.1);
    if let Some(p) = pb.finish() {
        stroke(pix, &p, accent, ctx.alpha * 0.6, s, Line::ROUND_ENDS, t);
    }
    if let Some(p) = PathBuilder::from_circle(at.0, at.1, 8.0 * s) {
        fill(pix, &p, accent, ctx.alpha, t);
    }
    let text = (pill.index + 1).to_string();
    let text_c = ctx.theme.palette.accent_text;
    label(pix, ctx, &text, at, 10.0 * s, text_c, ctx.alpha, t);
}

/// Pílulas C: só uma sombra longa e difusa, caindo para baixo e para a direita. Em repouso,
/// desenhada uma vez por medida da pílula ([`LONG_SHADOWS`]) e depois só composta; em
/// movimento, direto no quadro.
fn long_shadow(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let ((x, y), (w, h)) = (pill.center, pill.size);
    let r = ctx.theme.item.radius * s;
    // A caixa da sombra em volta do centro: à esquerda e em cima só a pílula (a 1ª camada
    // já desce 2,2 px e cresce 0,6), à direita e embaixo até a 10ª (22 px mais 6 de folga).
    // Só a pílula em repouso, num quadro que só desloca, vai para o cache: em movimento (abrir,
    // crescer no foco), a medida muda a cada quadro e cada uma seria uma camada nova.
    let at_rest = t.sx == 1.0
        && t.sy == 1.0
        && t.kx == 0.0
        && t.ky == 0.0
        && ctx
            .items
            .get(pill.index)
            .is_some_and(|i| i.size == pill.size);
    if !at_rest {
        long_shadow_paths(pix, (x, y), (w, h), r, s, ctx.alpha, t);
        return;
    }
    // O centro em quartos de pixel: a chave se repete entre pílulas e escalas próximas, e a
    // diferença (até 1/8 px) não se vê numa sombra difusa.
    let (x, y) = ((x * 4.0).round() / 4.0, (y * 4.0).round() / 4.0);
    let (left, top) = ((w / 2.0).ceil() + 2.0, (h / 2.0).ceil() + 2.0);
    let side = |half: f32| (half + LONG_REACH * s).ceil() + 2.0;
    let (pw, ph) = (left + side(w / 2.0), top + side(h / 2.0));
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let key = [w, h, r, s, fx, fy].map(f32::to_bits);
    LONG_SHADOWS.with_borrow_mut(|cache| {
        let hit = cache.iter().position(|(k, _)| *k == key);
        let at = match hit {
            Some(at) => at,
            None => {
                let Some(mut layer) = tiny_skia::Pixmap::new(pw as u32, ph as u32) else {
                    // Sem memória para a camada: direto no quadro.
                    long_shadow_paths(pix, (x, y), (w, h), r, s, ctx.alpha, t);
                    return;
                };
                let id = Transform::identity();
                long_shadow_paths(
                    &mut layer.as_mut(),
                    (left + fx, top + fy),
                    (w, h),
                    r,
                    s,
                    1.0,
                    id,
                );
                if cache.len() >= LONG_SHADOW_SLOTS {
                    cache.remove(0);
                }
                cache.push((key, layer));
                cache.len() - 1
            }
        };
        let Some((_, layer)) = cache.get(at) else {
            return;
        };
        let at = t.pre_translate(x.floor() - left, y.floor() - top);
        over_layer(pix, layer, at, ctx.alpha);
    });
}

/// Até onde a sombra longa passa da pílula, em px lógicos: o deslocamento e o crescimento da
/// última camada (22 + 6).
const LONG_REACH: f32 = 28.0;

/// Sombras longas por medida (largura, altura, raio, escala e o quarto de pixel do centro),
/// em alfa 1. São as pílulas de um menu em repouso, em uma ou duas escalas; ao passar disso,
/// sai a mais antiga.
const LONG_SHADOW_SLOTS: usize = 12;

thread_local! {
    static LONG_SHADOWS: RefCell<Vec<([u32; 6], tiny_skia::Pixmap)>> =
        const { RefCell::new(Vec::new()) };
}

/// A sombra longa em si: dez camadas de alfa baixo, cada uma mais longe e maior, centradas
/// em `center` + deslocamento.
fn long_shadow_paths(
    pix: &mut PixmapMut,
    (x, y): (f32, f32),
    (w, h): (f32, f32),
    r: f32,
    s: f32,
    alpha: f32,
    t: Transform,
) {
    for k in (1..=10).rev() {
        let d = k as f32 * 2.2 * s;
        let spread = k as f32 * 0.6 * s;
        let (w, h) = (w + 2.0 * spread, h + 2.0 * spread);
        if let Some(p) = key_rect(x + d, y + d, w, h, r + spread) {
            fill(pix, &p, BLACK, alpha * 0.07, t);
        }
    }
}

/// Pílulas D: linha-guia circular fina por trás das pílulas, com um ponto em cada vão.
fn guide_line(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = item_radius(ctx);
    if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
        stroke(pix, &p, hairline(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    let half = step(ctx) / 2.0;
    let mut dots = PathBuilder::new();
    for item in ctx.items {
        let a = item.angle + half;
        dots.push_circle(cx + r * a.cos(), cy + r * a.sin(), 2.2 * s);
    }
    // E um ponto no centro: a origem da guia.
    dots.push_circle(cx, cy, 2.0 * s);
    if let Some(p) = dots.finish() {
        fill(pix, &p, ctx.theme.palette.accent, ctx.alpha, t);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::family_check::assert_variants_distinct;

    #[test]
    fn comando_variants_are_distinct() {
        assert_variants_distinct("comando");
    }

    #[test]
    fn sombra_longa_guardada_sai_como_a_desenhada() {
        use super::super::{BackdropCtx, ItemGeom, PillBox};
        use super::{LONG_SHADOWS, long_shadow, long_shadow_paths};
        use tiny_skia::{Pixmap, Transform};
        let theme = crate::builtin_catalog().resolve("comando").expect("tema");
        let worst = |a: &Pixmap, b: &Pixmap| {
            a.data()
                .iter()
                .zip(b.data())
                .map(|(p, q)| p.abs_diff(*q))
                .max()
        };
        for (s, center) in [(1.0, (150.5, 120.25)), (2.0, (300.0, 240.0))] {
            let size = (48.0 * s, 48.0 * s);
            let items = [ItemGeom {
                center,
                angle: 0.0,
                size,
            }];
            let ctx = BackdropCtx {
                center: (196.0 * s, 196.0 * s),
                inner: 0.0,
                outer: 0.0,
                plate: 0.0,
                scale: s,
                tile: 392.0 * s,
                theme: &theme,
                items: &items,
                panel: false,
                alpha: 1.0,
                face: None,
            };
            let r = theme.item.radius * s;
            let side = (392.0 * s) as u32;
            let pill = PillBox::at_rest(0, &items[0]);
            let id = Transform::identity();
            // Em repouso e deslocada em pixel inteiro, igual à desenhada.
            for t in [id, Transform::from_translate(7.0, -3.0)] {
                let mut kept = Pixmap::new(side, side).expect("pixmap");
                let mut want = Pixmap::new(side, side).expect("pixmap");
                long_shadow_paths(&mut want.as_mut(), center, size, r, s, 1.0, t);
                long_shadow(&mut kept.as_mut(), &ctx, pill, t);
                let d = worst(&kept, &want);
                assert!(d.is_some_and(|d| d <= 2), "escala {s}: {d:?}");
                assert!(kept.data().iter().any(|v| *v > 0), "escala {s}: vazia");
            }
            // Em movimento (o quadro escala, ou a pílula cresce no foco): direto no quadro,
            // sem camada nova.
            let before = LONG_SHADOWS.with_borrow(Vec::len);
            let grown = PillBox {
                size: (52.0 * s, 52.0 * s),
                ..pill
            };
            let zoom = Transform::from_scale(0.9, 0.9);
            for (p, t) in [(pill, zoom), (grown, id)] {
                let mut kept = Pixmap::new(side, side).expect("pixmap");
                let mut want = Pixmap::new(side, side).expect("pixmap");
                long_shadow_paths(&mut want.as_mut(), p.center, p.size, r, s, 1.0, t);
                long_shadow(&mut kept.as_mut(), &ctx, p, t);
                assert_eq!(kept.data(), want.data(), "escala {s}: em movimento");
            }
            assert_eq!(LONG_SHADOWS.with_borrow(Vec::len), before);
            // Um centro a menos de 1/8 px cai no mesmo quarto de pixel: a mesma camada.
            let near = ItemGeom {
                center: (center.0 + 0.05, center.1 - 0.05),
                ..items[0]
            };
            let near_items = [near];
            let near_ctx = BackdropCtx {
                items: &near_items,
                ..ctx
            };
            let mut p = Pixmap::new(side, side).expect("pixmap");
            long_shadow(&mut p.as_mut(), &near_ctx, PillBox::at_rest(0, &near), id);
            assert_eq!(LONG_SHADOWS.with_borrow(Vec::len), before);
        }
        // Uma entrada por medida em repouso.
        assert_eq!(LONG_SHADOWS.with_borrow(Vec::len), 2);
    }
}
