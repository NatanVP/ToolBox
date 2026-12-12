//! Fundos do Memphis: anos 80, cores pop com contorno grosso de nanquim.
//!
//! - Disco: A o confete de hoje (genérico) · B borda em zigue-zague com sombra deslocada ·
//!   C listras diagonais · D meio disco e formas soltas, em composição.
//! - Anel: A cobrinhas · B confete · C listras inclinadas · D bolinhas pretas.
//! - Pílulas: A sombra preta sólida (vai com cada pílula) · B cobrinhas entre as pílulas ·
//!   C formas soltas espalhadas · D um adesivo de forma atrás de cada pílula.
//!
//! As cores pop vêm de `item.fill` do tema ([`swatches`]); o nanquim é `palette.text` e o
//! papel, `palette.background`.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use tiny_skia::{PathBuilder, PixmapMut, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, VariantLetter};

use super::shapes::{
    Line, annulus, circle, circle_slab, closed, fill_even_odd, gap_angles, item_fill, item_half,
    item_outline, item_radius, noise, other_than, pick, polar, polyline, regular, squiggle_line,
    squiggle_on_circle, star, stroke, swatches,
};
use super::{BackdropCtx, PillBox, each_pill, ring_band};
use crate::skin::fill;

/// Espessura do nanquim, em px lógicos (a borda dos itens do tema).
const INK: f32 = 3.0;

/// Desenha a versão; `false` quando a família não a tem (o Disco A cai no genérico).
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
        (Disco, A) => return false,
        (Disco, B) => zigzag_disc(pix, ctx, t),
        (Disco, C) => striped_disc(pix, ctx, t),
        (Disco, D) => composition(pix, ctx, t),
        (Anel, A) => squiggle_ring(pix, ctx, t),
        (Anel, B) => confetti_ring(pix, ctx, t),
        (Anel, C) => striped_ring(pix, ctx, t),
        (Anel, D) => dotted_ring(pix, ctx, t),
        (Pilulas, A) => {
            each_pill(ctx, |pill| pill_shadow(pix, ctx, pill, t));
        }
        (Pilulas, B) => squiggles_between(pix, ctx, t),
        (Pilulas, C) => scattered(pix, ctx, t),
        (Pilulas, D) => {
            each_pill(ctx, |pill| sticker(pix, ctx, pill, t));
        }
    }
    true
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
    use VariantLetter::{A, D};
    match (mode, letter) {
        (BackdropMode::Pilulas, A) => pill_shadow(pix, ctx, pill, t),
        (BackdropMode::Pilulas, D) => sticker(pix, ctx, pill, t),
        _ => return false,
    }
    true
}

/// Uma forma pop preenchida e contornada de nanquim.
fn inked(pix: &mut PixmapMut, ctx: &BackdropCtx, path: &tiny_skia::Path, c: Rgba, t: Transform) {
    let ink = ctx.theme.palette.text;
    fill(pix, path, c, ctx.alpha, t);
    stroke(pix, path, ink, ctx.alpha, INK * ctx.scale, Line::ROUND, t);
}

/// Disco B: papel com a borda em zigue-zague, contorno de nanquim e sombra pop deslocada.
fn zigzag_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let shadow = 5.0 * s;
    let r = ctx.plate - shadow - 2.0 * s;
    let Some(teeth) = star(ctx.center, r, r - 10.0 * s, 36, 0.0) else {
        return;
    };
    fill(
        pix,
        &teeth,
        pick(&sw, 1),
        ctx.alpha,
        t.pre_translate(shadow, shadow),
    );
    inked(pix, ctx, &teeth, p.background, t);
    // Um zigue-zague fino de cor por dentro, ecoando a borda.
    if let Some(inner) = star(ctx.center, 0.5 * r, 0.5 * r - 6.0 * s, 24, 0.0) {
        stroke(
            pix,
            &inner,
            pick(&sw, 0),
            ctx.alpha,
            2.5 * s,
            Line::ROUND,
            t,
        );
    }
}

/// Disco C: listras diagonais de nanquim dentro de um aro amarelo.
fn striped_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let sw = swatches(ctx.theme);
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let r = ctx.plate - 2.0 * s;
    let rim = 9.0 * s;
    if let Some(disc) = circle(c, r) {
        fill(pix, &disc, pick(&sw, 2), a, t);
    }
    if let Some(paper) = circle(c, r - rim) {
        fill(pix, &paper, p.background, a, t);
    }
    // As listras são fatias horizontais do disco, giradas 45° em volta do centro.
    let tilt = t.pre_concat(Transform::from_rotate_at(-45.0, c.0, c.1));
    let (w, gap) = (4.0 * s, 13.0 * s);
    let inner = r - rim;
    let mut y = -inner + gap / 2.0;
    let mut pb = PathBuilder::new();
    while y < inner {
        if let Some(slab) = circle_slab(c, inner, y, y + w) {
            pb.push_path(&slab);
        }
        y += gap;
    }
    if let Some(stripes) = pb.finish() {
        fill(pix, &stripes, p.text, a, tilt);
    }
    for rr in [r, r - rim] {
        if let Some(edge) = circle(c, rr) {
            stroke(pix, &edge, p.text, a, 2.5 * s, Line::ROUND, t);
        }
    }
}

/// Disco D: meio disco inclinado e formas soltas na outra metade, em composição.
fn composition(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let c = ctx.center;
    let r = ctx.plate - 3.0 * s;
    // A metade de cima, inclinada: a corda passa por duas pílulas (no menu de 8, a de baixo à
    // esquerda e a de cima à direita), e o meio disco cobre as que ficam entre elas.
    let n = ctx.items.len();
    let a0 = ctx
        .items
        .get(7 * n / 8)
        .map_or(225f32.to_radians(), |it| it.angle.rem_euclid(TAU));
    // A cor é uma que nenhuma pílula coberta usa: nenhuma some no meio disco.
    let covered: Vec<Rgba> = ctx
        .items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            let d = (it.angle - a0).rem_euclid(TAU);
            d > 0.1 && d < PI - 0.1
        })
        .filter_map(|(i, _)| item_fill(ctx.theme, i))
        .collect();
    let steps = 40;
    let half = closed((0..=steps).map(|j| polar(c, r, a0 + PI * j as f32 / steps as f32)));
    if let Some(half) = half {
        inked(pix, ctx, &half, other_than(&sw, &covered), t);
    }
    // Quanto a composição gira em relação à metade de cima reta.
    let tilt = a0 - PI;
    // Bolinhas de nanquim na metade cheia, em grade.
    let mut dots = PathBuilder::new();
    for row in 1..=3 {
        for col in -4..=4 {
            let (x, y) = (col as f32 * 18.0 * s, -(row as f32) * 18.0 * s - 0.35 * r);
            let (x, y) = rotate((x, y), tilt);
            if x.hypot(y) < r - 10.0 * s {
                dots.push_circle(c.0 + x, c.1 + y, 2.6 * s);
            }
        }
    }
    if let Some(dots) = dots.finish() {
        fill(pix, &dots, ctx.theme.palette.text, ctx.alpha, t);
    }
    // Na metade vazia, por dentro das pílulas: um triângulo, um círculo e uma cobrinha.
    let inside = item_radius(ctx) - item_half(ctx);
    let at = |deg: f32| deg.to_radians() + tilt;
    if let Some(tri) = regular(polar(c, 0.5 * inside, at(15.0)), 0.3 * inside, 3, -0.4) {
        inked(pix, ctx, &tri, pick(&sw, 1), t);
    }
    if let Some(dot) = circle(polar(c, 0.55 * inside, at(130.0)), 0.18 * inside) {
        inked(pix, ctx, &dot, pick(&sw, 2), t);
    }
    let from = polar(c, 0.75 * inside, at(95.0));
    if let Some(sq) = squiggle_line(from, tilt - 0.7, 0.6 * inside, 4.0 * s, 2.5) {
        stroke(pix, &sq, pick(&sw, 3), ctx.alpha, 5.0 * s, Line::ROUND, t);
    }
}

/// `(x, y)` girado `a` radianos em volta da origem.
fn rotate((x, y): (f32, f32), a: f32) -> (f32, f32) {
    let (sin, cos) = a.sin_cos();
    (x * cos - y * sin, x * sin + y * cos)
}

/// Anel A: cobrinhas coloridas correndo pela borda de dentro e de fora da faixa.
fn squiggle_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let (ri, ro) = ring_band(ctx);
    for (row, (r, n, off)) in [(ro - 7.0 * s, 12, 0.0), (ri + 7.0 * s, 8, 0.5)]
        .into_iter()
        .enumerate()
    {
        let arc = TAU * r / n as f32;
        for j in 0..n {
            let a = (j as f32 + off) * TAU / n as f32;
            let path = squiggle_on_circle(ctx.center, r, a, 0.72 * arc, 4.0 * s, 2.0);
            if let Some(path) = path {
                let color = pick(&sw, j as usize + row);
                stroke(pix, &path, color, ctx.alpha, 4.5 * s, Line::ROUND, t);
            }
        }
    }
}

/// Anel B: confete, losangos, triângulos, bolinhas e palitos espalhados pela faixa.
fn confetti_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let ink = ctx.theme.palette.text;
    let s = ctx.scale;
    let (ri, ro) = ring_band(ctx);
    let (lo, hi) = (ri + 6.0 * s, ro - 6.0 * s);
    let n = 76;
    for j in 0..n {
        let ang = j as f32 / n as f32 * TAU + noise(j, 31) * 0.05;
        let c = polar(ctx.center, lo + (hi - lo) * noise(j, 32), ang);
        let rot = noise(j, 33) * TAU;
        let size = (4.0 + 3.0 * noise(j, 34)) * s;
        let color = if j % 5 == 0 {
            ink
        } else {
            pick(&sw, j as usize)
        };
        match j % 4 {
            0 => {
                if let Some(p) = regular(c, size, 4, rot) {
                    fill(pix, &p, color, ctx.alpha, t);
                }
            }
            1 => {
                if let Some(p) = regular(c, size, 3, rot) {
                    fill(pix, &p, color, ctx.alpha, t);
                }
            }
            2 => {
                if let Some(p) = circle(c, 0.7 * size) {
                    fill(pix, &p, color, ctx.alpha, t);
                }
            }
            _ => {
                let (dx, dy) = (size * rot.cos(), size * rot.sin());
                if let Some(p) = polyline([(c.0 - dx, c.1 - dy), (c.0 + dx, c.1 + dy)]) {
                    stroke(pix, &p, color, ctx.alpha, 2.5 * s, Line::ROUND, t);
                }
            }
        }
    }
}

/// Anel C: faixa de papel com listras inclinadas de cor e bordas de nanquim.
fn striped_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let sw = swatches(ctx.theme);
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (ri, ro) = ring_band(ctx);
    if let Some(ring) = annulus(c, ri, ro) {
        fill_even_odd(pix, &ring, p.background, a, t);
    }
    let n = 40;
    let w = TAU / n as f32;
    // A borda de fora vai adiantada: as listras ficam inclinadas.
    let skew = 0.14;
    let mut pb = PathBuilder::new();
    for j in 0..n {
        let a0 = j as f32 * w;
        let a1 = a0 + w / 2.0;
        if let Some(q) = closed([
            polar(c, ri, a0),
            polar(c, ro, a0 + skew),
            polar(c, ro, a1 + skew),
            polar(c, ri, a1),
        ]) {
            pb.push_path(&q);
        }
    }
    if let Some(stripes) = pb.finish() {
        fill(pix, &stripes, pick(&sw, 1), a, t);
    }
    if let Some(ring) = annulus(c, ri, ro) {
        stroke(pix, &ring, p.text, a, INK * s, Line::ROUND, t);
    }
}

/// Anel D: só bolinhas pretas, em três fileiras desencontradas.
fn dotted_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let s = ctx.scale;
    let (ri, ro) = ring_band(ctx);
    let mid = (ri + ro) / 2.0;
    let mut pb = PathBuilder::new();
    for (row, (r, dot)) in [(ri + 5.0 * s, 3.0), (mid, 4.2), (ro - 5.0 * s, 3.0)]
        .into_iter()
        .enumerate()
    {
        let n = (TAU * r / (15.0 * s)).floor().max(3.0) as u32;
        let off = if row == 1 { 0.5 } else { 0.0 };
        for j in 0..n {
            let (x, y) = polar(ctx.center, r, (j as f32 + off) * TAU / n as f32);
            pb.push_circle(x, y, dot * s);
        }
    }
    if let Some(dots) = pb.finish() {
        fill(pix, &dots, ctx.theme.palette.text, ctx.alpha, t);
    }
}

/// Pílulas A: sombra preta sólida, deslocada para baixo e à direita, na forma da pílula. O
/// menu a desenha com o movimento e o foco da pílula ([`super::pill_shadow`]).
fn pill_shadow(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let (theme, scale, alpha) = (ctx.theme, ctx.scale, ctx.alpha);
    if let Some(path) = item_outline(theme, pill.index, pill.center, pill.size, 0.0) {
        let k = 5.0 * scale;
        fill(pix, &path, theme.palette.text, alpha, t.pre_translate(k, k));
    }
}

/// Pílulas B: uma cobrinha de cor em cada vão, de dentro para fora, com sombra de nanquim.
fn squiggles_between(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let ir = item_radius(ctx);
    let len = 54.0 * s;
    for (i, gap) in gap_angles(ctx) {
        let from = polar(ctx.center, ir - len / 2.0, gap);
        let Some(path) = squiggle_line(from, gap, len, 4.5 * s, 2.5) else {
            continue;
        };
        let k = 2.0 * s;
        stroke(
            pix,
            &path,
            ctx.theme.palette.text,
            ctx.alpha,
            5.0 * s,
            Line::ROUND,
            t.pre_translate(k, k),
        );
        stroke(
            pix,
            &path,
            pick(&sw, i + 1),
            ctx.alpha,
            5.0 * s,
            Line::ROUND,
            t,
        );
    }
}

/// Pílulas C: formas soltas (triângulo, meia-lua, aro, zigue-zague) espalhadas em volta.
fn scattered(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let ink = ctx.theme.palette.text;
    let (s, a) = (ctx.scale, ctx.alpha);
    let ir = item_radius(ctx);
    let half = item_half(ctx);
    let size = 12.0 * s;
    let lim = ctx.max_radius() - size - 4.0 * s;
    // Duas formas por vão, uma por fora e outra por dentro das pílulas, alternando o lado.
    let spots = gap_angles(ctx).flat_map(|(g, gap)| [(2 * g, gap), (2 * g + 1, gap)]);
    for (i, gap) in spots {
        let r = if (i + i / 2) % 2 == 0 {
            (ir + half + 12.0 * s).min(lim)
        } else {
            ir - half - 10.0 * s
        };
        let c = polar(ctx.center, r, gap + (noise(i as u32, 41) - 0.5) * 0.3);
        let rot = noise(i as u32, 42) * TAU;
        let color = pick(&sw, i / 2 + i % 2 * 2);
        match (i + i / 4) % 4 {
            0 => {
                if let Some(p) = regular(c, size, 3, rot) {
                    inked(pix, ctx, &p, color, t);
                }
            }
            1 => {
                let steps = 16;
                let moon =
                    closed((0..=steps).map(|j| polar(c, size, rot + PI * j as f32 / steps as f32)));
                if let Some(p) = moon {
                    inked(pix, ctx, &p, color, t);
                }
            }
            2 => {
                if let Some(p) = circle(c, 0.8 * size) {
                    stroke(pix, &p, ink, a, 5.5 * s, Line::ROUND, t);
                    stroke(pix, &p, color, a, 3.0 * s, Line::ROUND, t);
                }
            }
            _ => {
                let (dx, dy) = (rot.cos(), rot.sin());
                let zig = (0..5).map(|j| {
                    let u = (j as f32 - 2.0) * 0.5 * size;
                    let side = if j % 2 == 0 { -0.45 } else { 0.45 } * size;
                    (c.0 + dx * u - dy * side, c.1 + dy * u + dx * side)
                });
                if let Some(p) = polyline(zig) {
                    stroke(pix, &p, color, a, 3.5 * s, Line::ROUND, t);
                }
            }
        }
    }
    // E confete miúdo de nanquim perto do centro, fora do botão de voltar.
    let mut dots = PathBuilder::new();
    for j in 0..10u32 {
        let ang = j as f32 / 10.0 * TAU + noise(j, 43);
        let (x, y) = polar(ctx.center, ir - half - 24.0 * s, ang);
        dots.push_circle(x, y, 1.8 * s);
    }
    if let Some(dots) = dots.finish() {
        fill(pix, &dots, ink, a, t);
    }
}

/// Pílulas D: um adesivo de forma (estouro, círculo, triângulo, losango) atrás da pílula,
/// maior que ela, girado, numa cor diferente da dela.
fn sticker(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let i = pill.index;
    let item = pill.geom(ctx);
    let half = item.size.0.max(item.size.1) / 2.0;
    let lim = ctx.max_radius() - 3.0 * s;
    let rot = (noise(i as u32, 51) - 0.5) * 0.9;
    let out = polar(item.center, 5.0 * s, item.angle);
    let c = (out.0 + 3.0 * s, out.1 - 3.0 * s);
    // O adesivo cresce até onde cabe no tile.
    let far = (c.0 - ctx.center.0).hypot(c.1 - ctx.center.1);
    let r = (1.4 * half).min(lim - far);
    let color = pick(&sw, i + 2);
    let path = match i % 4 {
        0 => star(c, r, 0.78 * r, 12, rot),
        1 => circle(c, 0.92 * r),
        // O triângulo inscrito some atrás da pílula: cresce para as pontas aparecerem.
        2 => regular(c, (1.3 * r).min(lim - far), 3, rot - FRAC_PI_2),
        _ => regular(c, 0.95 * r, 4, rot),
    };
    if let Some(path) = path {
        inked(pix, ctx, &path, color, t);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn memphis_variants_are_distinct() {
        super::super::family_check::assert_variants_distinct("memphis");
    }
}
