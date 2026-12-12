//! Fundos do Jellykit: gelatina, bala e confeitaria, nas cores do tema.
//!
//! - Disco: A o genérico · B gelatina com brilho no topo · C nuvem de borda ondulada ·
//!   D poá pastel.
//! - Anel: A rosquinha com cobertura · B rosquinha com granulado · C bolhas encostadas ·
//!   D fita recortada em ondas.
//! - Pílulas: A sombra rosa macia (vai com cada pílula) · B bolhas soltas nos vãos ·
//!   C cada pílula sobre uma gota · D estrelinhas e corações nos vãos.
//!
//! As cores de bala saem do acento do tema girado no círculo de cores ([`candy`]).

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use tiny_skia::{PathBuilder, PixmapMut, Rect, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, Theme, VariantLetter};

use super::shapes::{
    Line, WHITE, annulus, circle, closed, fill_even_odd, gap_angles, heart, hue_shift, item_half,
    item_outline, item_radius, mix, noise, polar, polyline, star, step, stroke, wavy_circle,
};
use super::{BackdropCtx, PillBox, each_pill, ring_band};
use crate::skin::fill;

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
        (Disco, B) => jelly(pix, ctx, t),
        (Disco, C) => cloud(pix, ctx, t),
        (Disco, D) => polka(pix, ctx, t),
        (Anel, A) => donut(pix, ctx, t, false),
        (Anel, B) => donut(pix, ctx, t, true),
        (Anel, C) => bubble_ring(pix, ctx, t),
        (Anel, D) => wave_ribbon(pix, ctx, t),
        (Pilulas, A) => {
            each_pill(ctx, |pill| pill_shadow(pix, ctx, pill, t));
        }
        (Pilulas, B) => loose_bubbles(pix, ctx, t),
        (Pilulas, C) => {
            each_pill(ctx, |pill| droplet(pix, ctx, pill, t));
        }
        (Pilulas, D) => sweets(pix, ctx, t),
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
    use VariantLetter::{A, C};
    match (mode, letter) {
        (BackdropMode::Pilulas, A) => pill_shadow(pix, ctx, pill, t),
        (BackdropMode::Pilulas, C) => droplet(pix, ctx, pill, t),
        _ => return false,
    }
    true
}

/// Quatro cores de bala: o acento e ele girado para hortelã, lilás e pêssego.
fn candy(theme: &Theme) -> [Rgba; 4] {
    let a = theme.palette.accent;
    [
        a,
        hue_shift(a, 150.0),
        hue_shift(a, 245.0),
        hue_shift(a, 60.0),
    ]
}

/// Uma bolha de sabão: corpo claro translúcido, contorno do acento e um brilho.
fn bubble(pix: &mut PixmapMut, ctx: &BackdropCtx, c: (f32, f32), r: f32, t: Transform) {
    let p = &ctx.theme.palette;
    let a = ctx.alpha;
    let s = ctx.scale;
    if let Some(body) = circle(c, r) {
        fill(pix, &body, mix(p.surface, p.accent, 0.15), 0.85 * a, t);
        stroke(
            pix,
            &body,
            mix(p.accent, p.text, 0.1),
            a,
            1.6 * s,
            Line::ROUND,
            t,
        );
    }
    if let Some(shine) = circle((c.0 - 0.35 * r, c.1 - 0.38 * r), 0.24 * r) {
        fill(pix, &shine, WHITE, 0.9 * a, t);
    }
}

/// Disco B: gelatina rosa com o fundo mais escuro embaixo e o brilho especular no topo.
fn jelly(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (c, r, a) = (ctx.center, ctx.plate, ctx.alpha);
    if let Some(base) = circle(c, r) {
        fill(pix, &base, mix(p.accent, p.text, 0.12), a, t);
    }
    // O corpo sobe um pouco: sobra uma meia-lua escura embaixo, o volume da gelatina.
    if let Some(body) = circle((c.0, c.1 - 0.06 * r), 0.94 * r) {
        fill(pix, &body, mix(p.accent, WHITE, 0.4), a, t);
    }
    if let Some(core) = circle((c.0, c.1 + 0.12 * r), 0.62 * r) {
        fill(pix, &core, mix(p.accent, WHITE, 0.62), 0.6 * a, t);
    }
    // Brilho especular: uma elipse deitada no alto à esquerda e um ponto ao lado.
    let (hx, hy) = (c.0 - 0.3 * r, c.1 - 0.62 * r);
    if let Some(oval) = Rect::from_xywh(hx - 0.3 * r, hy - 0.1 * r, 0.6 * r, 0.2 * r)
        .and_then(PathBuilder::from_oval)
    {
        let tilt = t.pre_concat(Transform::from_rotate_at(-24.0, hx, hy));
        fill(pix, &oval, WHITE, 0.85 * a, tilt);
    }
    if let Some(dot) = circle((c.0 + 0.12 * r, c.1 - 0.74 * r), 0.05 * r) {
        fill(pix, &dot, WHITE, 0.85 * a, t);
    }
}

/// Disco C: nuvem, um disco com a borda em calombos, contornada pelo acento.
fn cloud(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let s = ctx.scale;
    let a = ctx.alpha;
    let cloud_path = |r: f32| {
        let n = 14;
        let bump = r * (PI / n as f32).sin() * 1.15;
        let mut pb = PathBuilder::new();
        pb.push_circle(ctx.center.0, ctx.center.1, r - bump);
        for j in 0..n {
            let (x, y) = polar(ctx.center, r - bump, j as f32 * TAU / n as f32);
            pb.push_circle(x, y, bump);
        }
        pb.finish()
    };
    if let Some(edge) = cloud_path(ctx.plate) {
        fill(pix, &edge, mix(p.accent, p.border, 0.35), a, t);
    }
    if let Some(body) = cloud_path(ctx.plate - 3.0 * s) {
        fill(pix, &body, mix(p.background, p.accent, 0.1), a, t);
    }
    // Uma segunda nuvem, mais para dentro: a nuvem fofa em camadas.
    if let Some(inner) = cloud_path(ctx.plate * 0.62) {
        fill(pix, &inner, mix(p.surface, p.accent, 0.05), 0.8 * a, t);
    }
}

/// Disco D: poá, bolinhas pastel em grade alternada sobre um disco creme.
fn polka(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c, r) = (ctx.scale, ctx.alpha, ctx.center, ctx.plate);
    if let Some(base) = circle(c, r) {
        fill(pix, &base, mix(p.background, p.accent, 0.06), a, t);
    }
    // O contorno vai por dentro do prato: centrado na borda, metade passaria do tile.
    if let Some(edge) = circle(c, r - 1.5 * s) {
        let color = mix(p.accent, WHITE, 0.3);
        stroke(pix, &edge, color, a, 3.0 * s, Line::ROUND, t);
    }
    let colors = candy(ctx.theme).map(|k| mix(k, WHITE, 0.25));
    let (gap, dot) = (30.0 * s, 5.0 * s);
    let rows = (r / gap).ceil() as i32 + 1;
    let mut paths: [PathBuilder; 4] = Default::default();
    for row in -rows..=rows {
        let shift = if row.rem_euclid(2) == 0 {
            0.0
        } else {
            gap / 2.0
        };
        for col in -rows..=rows {
            let (dx, dy) = (col as f32 * gap + shift, row as f32 * gap * 0.866);
            if dx.hypot(dy) + dot > r - 6.0 * s {
                continue;
            }
            let k = (row + col).rem_euclid(4) as usize;
            paths[k].push_circle(c.0 + dx, c.1 + dy, dot);
        }
    }
    for (pb, color) in paths.into_iter().zip(colors) {
        if let Some(path) = pb.finish() {
            fill(pix, &path, color, a, t);
        }
    }
}

/// Anel A e B: rosquinha, massa dourada e a cobertura de acento com a borda escorrida. A
/// versão B leva a cobertura mais clara e granulado colorido.
fn donut(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform, sprinkles: bool) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (ri, ro) = ring_band(ctx);
    let dough = mix(hue_shift(p.accent, 40.0), p.background, 0.2);
    if let Some(ring) = annulus(c, ri, ro) {
        fill_even_odd(pix, &ring, dough, a, t);
        stroke(
            pix,
            &ring,
            mix(dough, p.text, 0.18),
            a,
            1.5 * s,
            Line::ROUND,
            t,
        );
    }
    let icing = if sprinkles {
        mix(p.accent, WHITE, 0.45)
    } else {
        p.accent
    };
    // A cobertura: borda de fora e de dentro onduladas, como calda escorrendo.
    let amp = 3.0 * s;
    let mut pb = PathBuilder::new();
    for path in [
        wavy_circle(c, ro - 10.0 * s, amp, 11, 0.0),
        wavy_circle(c, ri + 10.0 * s, amp, 9, 1.0),
    ]
    .into_iter()
    .flatten()
    {
        pb.push_path(&path);
    }
    if let Some(cover) = pb.finish() {
        fill_even_odd(pix, &cover, icing, a, t);
    }
    // Brilho da cobertura, no alto à esquerda.
    let mid = (ri + ro) / 2.0 + (ro - ri) * 0.18;
    if let Some(shine) =
        polyline((0..=12).map(|j| polar(c, mid, PI * 1.12 + j as f32 / 12.0 * 0.45)))
    {
        stroke(pix, &shine, WHITE, 0.7 * a, 4.0 * s, Line::ROUND, t);
    }
    if !sprinkles {
        return;
    }
    let colors = candy(ctx.theme).map(|k| mix(k, p.text, 0.12));
    let (lo, hi) = (ri + 15.0 * s, ro - 15.0 * s);
    let n = 72;
    for j in 0..n {
        let ang = j as f32 / n as f32 * TAU + noise(j, 1) * 0.07;
        let rad = lo + (hi - lo) * noise(j, 2);
        let rot = noise(j, 3) * PI;
        let (x, y) = polar(c, rad, ang);
        let (dx, dy) = (3.5 * s * rot.cos(), 3.5 * s * rot.sin());
        if let Some(bar) = polyline([(x - dx, y - dy), (x + dx, y + dy)]) {
            let color = colors[j as usize % colors.len()];
            stroke(pix, &bar, color, a, 2.6 * s, Line::ROUND, t);
        }
    }
}

/// Anel C: bolhas encostadas, grandes e pequenas alternadas, na volta dos itens. As grandes
/// caem nos vãos e as pequenas, sob as pílulas, escapam para fora e para dentro.
fn bubble_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let s = ctx.scale;
    let ir = item_radius(ctx);
    let pairs = ctx.items.len().max(6);
    // Raios das bolhas grande e pequena: vizinhas se tocam e a volta fecha certinho.
    let sum = PI * ir / pairs as f32;
    let (big, small) = (0.6 * sum, 0.4 * sum);
    let lim = ctx.max_radius() - 2.0 * s;
    let mut ang = -FRAC_PI_2 + PI / pairs as f32;
    for j in 0..2 * pairs {
        let (r, rad) = if j % 2 == 0 {
            (big, ir)
        } else {
            // A pequena sai um pouco para fora ou para dentro, alternando.
            let side = if j % 4 == 1 { 1.0 } else { -1.0 };
            (small, ir + side * (item_half(ctx) + 0.2 * small))
        };
        bubble(pix, ctx, polar(ctx.center, rad, ang), r.min(lim - rad), t);
        ang += sum / ir;
    }
}

/// Anel D: fita de bala recortada em ondas, com um pontilhado branco no meio.
fn wave_ribbon(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (ri, ro) = ring_band(ctx);
    let amp = 5.0 * s;
    let outer = ro.min(ctx.max_radius() - 2.0 * s) - amp;
    let inner = ri + amp;
    let mut pb = PathBuilder::new();
    let edges = [
        wavy_circle(c, outer, amp, 16, 0.0),
        wavy_circle(c, inner, amp, 16, 0.0),
    ];
    for path in edges.iter().flatten() {
        pb.push_path(path);
    }
    if let Some(ribbon) = pb.finish() {
        fill_even_odd(pix, &ribbon, mix(p.accent, p.background, 0.5), a, t);
    }
    for path in edges.iter().flatten() {
        stroke(pix, path, p.accent, a, 2.0 * s, Line::ROUND, t);
    }
    let mid = (inner + outer) / 2.0;
    let n = 48;
    let mut dots = PathBuilder::new();
    for j in 0..n {
        let ang = j as f32 / n as f32 * TAU;
        let (x, y) = polar(c, mid + amp * (ang * 16.0).sin(), ang);
        dots.push_circle(x, y, 1.8 * s);
    }
    if let Some(dots) = dots.finish() {
        fill(pix, &dots, WHITE, a, t);
    }
}

/// Pílulas A: sombra rosa macia na forma de cada pílula, em camadas. O menu a desenha com o
/// movimento e o foco da pílula ([`super::pill_shadow`]).
fn pill_shadow(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let (theme, scale, alpha) = (ctx.theme, ctx.scale, ctx.alpha);
    let color = mix(theme.palette.accent, theme.palette.text, 0.08);
    let drop = t.pre_translate(0.0, 4.0 * scale);
    for spread in [2.0, 5.0, 9.0] {
        if let Some(path) = item_outline(theme, pill.index, pill.center, pill.size, spread * scale)
        {
            fill(pix, &path, color, 0.16 * alpha, drop);
        }
    }
}

/// Pílulas B: bolhas pequenas soltas nos vãos entre as pílulas.
fn loose_bubbles(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let s = ctx.scale;
    let ir = item_radius(ctx);
    let half = item_half(ctx);
    for (i, gap) in gap_angles(ctx) {
        let j = i as u32;
        let wobble = (noise(j, 11) - 0.5) * 0.08;
        let c = ctx.center;
        bubble(pix, ctx, polar(c, ir - 4.0 * s, gap + wobble), 9.0 * s, t);
        bubble(pix, ctx, polar(c, ir + 16.0 * s, gap - wobble), 5.5 * s, t);
        bubble(
            pix,
            ctx,
            polar(c, ir - 22.0 * s, gap + 2.0 * wobble),
            4.0 * s,
            t,
        );
    }
    // E uma bolhinha por fora de cada pílula.
    for (i, item) in ctx.items.iter().enumerate() {
        let off = (noise(i as u32, 12) - 0.5) * 0.25;
        let r = (ir + half + 10.0 * s).min(ctx.max_radius() - 6.0 * s);
        bubble(pix, ctx, polar(ctx.center, r, item.angle + off), 3.5 * s, t);
    }
}

/// Pílulas C: a pílula sobre uma gota, com a ponta para fora do menu (as gotas vizinhas não
/// se encostam).
fn droplet(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a) = (ctx.scale, ctx.alpha);
    let item = pill.geom(ctx);
    let r0 = item.size.0.max(item.size.1) / 2.0 + 7.0 * s;
    let lim = ctx.max_radius() - 3.0 * s;
    let body = mix(p.accent, WHITE, 0.45);
    let (x, y) = item.center;
    let d = item.angle;
    // A ponta sai até 1,9 raio; perto da borda do tile, encolhe.
    let tip_at = |k: f32| polar((x, y), k * r0, d);
    let far = |k: f32| {
        let (tx, ty) = tip_at(k);
        (tx - ctx.center.0).hypot(ty - ctx.center.1) > lim
    };
    let mut k: f32 = 1.9;
    while k > 1.2 && far(k) {
        k -= 0.05;
    }
    // Pontos de tangência da ponta com o círculo.
    let theta = (1.0 / k).acos();
    let (from, to) = (d + theta, d + TAU - theta);
    let steps = 32;
    let arc = (0..=steps).map(|j| polar((x, y), r0, from + (to - from) * j as f32 / steps as f32));
    if let Some(path) = closed(std::iter::once(tip_at(k)).chain(arc)) {
        fill(pix, &path, body, a, t);
        stroke(pix, &path, p.accent, a, 2.0 * s, Line::ROUND, t);
    }
    // Brilho perto da ponta.
    if let Some(shine) = circle(polar((x, y), 0.95 * r0, d - 0.35), 0.12 * r0) {
        fill(pix, &shine, WHITE, 0.9 * a, t);
    }
}

/// Pílulas D: estrelinhas e corações minúsculos nos vãos, com pontinhos em volta.
fn sweets(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a) = (ctx.scale, ctx.alpha);
    let ir = item_radius(ctx);
    let colors = candy(ctx.theme);
    let mut dots = PathBuilder::new();
    for (i, gap) in gap_angles(ctx) {
        let c = polar(ctx.center, ir, gap);
        let color = mix(colors[i % colors.len()], p.text, 0.1);
        let shape = if i % 2 == 0 {
            star(c, 8.0 * s, 3.4 * s, 5, noise(i as u32, 21) * 0.6)
        } else {
            heart(c, 6.5 * s)
        };
        if let Some(path) = shape {
            fill(pix, &path, color, a, t);
        }
        for (dr, da) in [(-19.0, 0.06), (18.0, -0.05)] {
            let (x, y) = polar(ctx.center, ir + dr * s, gap + da);
            dots.push_circle(x, y, 1.7 * s);
        }
        // Brilhinho de quatro pontas mais para dentro, em metade dos vãos.
        let at = polar(ctx.center, ir - 30.0 * s, gap - 0.1 * step(ctx));
        if i % 2 == 1
            && let Some(spark) = star(at, 4.0 * s, 1.2 * s, 4, 0.0)
        {
            fill(pix, &spark, p.accent, a, t);
        }
    }
    if let Some(dots) = dots.finish() {
        fill(pix, &dots, p.muted, a, t);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn jellykit_variants_are_distinct() {
        super::super::family_check::assert_variants_distinct("jellykit");
    }
}
