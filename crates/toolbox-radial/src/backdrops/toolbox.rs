//! Fundos da família ToolBox: azul técnico, de radar e instrumento.
//!
//! - Disco: A o de hoje · B grade polar fina · C vidro escuro com borda ciano luminosa ·
//!   D mostrador com marcas de graduação na borda.
//! - Anel: A faixa lisa com borda ciano fina · B anel de radar com tracinhos de grau e a
//!   varredura parada · C trilho de dois anéis finos sob as pílulas · D um arco por fatia.
//! - Pílulas: A sombra suave (genérica) · B constelação, linhas do centro a cada pílula ·
//!   C halo ciano curto atrás de cada pílula · D trilho pontilhado no círculo das pílulas.
//!
//! O "ciano" é o destaque do tema clareado: num tema do usuário, vem do destaque dele.

use std::f32::consts::{FRAC_PI_2, TAU};

use tiny_skia::{PathBuilder, PixmapMut, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, RingStyle, VariantLetter};

use super::shapes::{
    Line, band_path, fill_even_odd, fill_linear, fill_radial, glow, item_radius, item_shape,
    lighten, plate_color, plate_path, step, stroke, tone,
};
use super::{BackdropCtx, PillBox, each_pill, ring_band};
use crate::skin::{arc, fill, wedge};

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
        (Disco, B) => polar_grid(pix, ctx, t),
        (Disco, C) => glass(pix, ctx, t),
        (Disco, D) => dial(pix, ctx, t),
        (Anel, A) => rimmed_band(pix, ctx, t),
        (Anel, B) => radar(pix, ctx, t),
        (Anel, C) => rails(pix, ctx, t),
        (Anel, D) => slice_arcs(pix, ctx, t),
        (Pilulas, B) => constellation(pix, ctx, t),
        (Pilulas, C) => each_pill(ctx, |pill| halo(pix, ctx, pill, t)),
        (Pilulas, D) => dotted_track(pix, ctx, t),
        (Disco, A) | (Pilulas, A) => false,
    }
}

/// O destaque clareado, o "ciano" da família.
fn cyan(ctx: &BackdropCtx) -> Rgba {
    lighten(ctx.theme.palette.accent, 0.4)
}

/// O tema é o visual original, de fatias encostadas: do fundo só se veem o furo, a borda de
/// fora e os vãos entre as fatias.
fn slices(ctx: &BackdropCtx) -> bool {
    ctx.theme.ring.style == RingStyle::Slices
}

/// Um fio em cada vão entre as fatias, do raio `r0` ao `r1` (só no visual original).
fn seams(pix: &mut PixmapMut, ctx: &BackdropCtx, (r0, r1): (f32, f32), alpha: f32, t: Transform) {
    if !slices(ctx) {
        return;
    }
    let (cx, cy) = ctx.center;
    let half = step(ctx) / 2.0;
    let mut pb = PathBuilder::new();
    for item in ctx.items {
        let a = item.angle + half;
        pb.move_to(cx + r0 * a.cos(), cy + r0 * a.sin());
        pb.line_to(cx + r1 * a.cos(), cy + r1 * a.sin());
    }
    if let Some(p) = pb.finish() {
        stroke(
            pix,
            &p,
            cyan(ctx),
            ctx.alpha * alpha,
            ctx.scale,
            Line::ROUND_ENDS,
            t,
        );
    }
}

/// Disco cheio na cor do fundo (ou da superfície, no tema sem fundo).
fn base_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    if let Some(p) = plate_path(ctx, ctx.plate) {
        fill(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
}

/// Disco B: grade polar fina, círculos a cada 24 px e um raio a cada 30°.
fn polar_grid(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    base_disc(pix, ctx, t);
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = ctx.plate - 3.0 * s;
    let mut pb = PathBuilder::new();
    let mut ring = 24.0 * s;
    while ring < r {
        pb.push_circle(cx, cy, ring);
        ring += 24.0 * s;
    }
    // Os raios: um a cada 30°; no visual original, nos vãos entre as fatias, onde aparecem.
    let spokes: Vec<f32> = if slices(ctx) {
        let half = step(ctx) / 2.0;
        ctx.items.iter().map(|i| i.angle + half).collect()
    } else {
        (0..12).map(|k| k as f32 * TAU / 12.0).collect()
    };
    for a in spokes {
        pb.move_to(cx + 12.0 * s * a.cos(), cy + 12.0 * s * a.sin());
        pb.line_to(cx + r * a.cos(), cy + r * a.sin());
    }
    if let Some(p) = pb.finish() {
        stroke(
            pix,
            &p,
            ctx.theme.palette.accent,
            ctx.alpha * 0.45,
            s,
            Line::ROUND_ENDS,
            t,
        );
    }
    // A borda da grade, um pouco mais firme.
    if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
        stroke(pix, &p, cyan(ctx), ctx.alpha * 0.6, s, Line::ROUND_ENDS, t);
    }
    true
}

/// Disco C: vidro escuro com reflexo no alto e a borda ciano acesa.
fn glass(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = ctx.plate;
    let Some(disc) = plate_path(ctx, r) else {
        return false;
    };
    let dark = tone(plate_color(ctx), 0.88);
    fill(pix, &disc, dark, ctx.alpha, t);
    // Reflexo: branco fraco que some até o meio do disco.
    let white = Rgba::new(255, 255, 255, 255);
    let stops = [(0.0, tone(white, 0.10)), (1.0, tone(white, 0.0))];
    fill_linear(pix, &disc, ((cx, cy - r), (cx, cy)), &stops, ctx.alpha, t);
    // Borda luminosa por dentro do disco: o brilho largo não passa do raio.
    let edge = r - 5.0 * s;
    if let Some(p) = plate_path(ctx, edge) {
        let layers = [
            (10.0 * s, 0.08),
            (6.0 * s, 0.16),
            (3.0 * s, 0.35),
            (1.5 * s, 1.0),
        ];
        glow(pix, &p, cyan(ctx), ctx.alpha, &layers, t);
    }
    true
}

/// Disco D: mostrador, com uma marca a cada 5° e marcas longas nas direções dos itens.
fn dial(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    base_disc(pix, ctx, t);
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = ctx.plate - 3.0 * s;
    let mut minor = PathBuilder::new();
    let mut major = PathBuilder::new();
    for k in 0..72 {
        let a = k as f32 * TAU / 72.0 - FRAC_PI_2;
        let (len, pb) = if k % 9 == 0 {
            (11.0 * s, &mut major)
        } else if k % 3 == 0 {
            (7.0 * s, &mut minor)
        } else {
            (4.0 * s, &mut minor)
        };
        pb.move_to(cx + r * a.cos(), cy + r * a.sin());
        pb.line_to(cx + (r - len) * a.cos(), cy + (r - len) * a.sin());
    }
    let muted = ctx.theme.palette.muted;
    if let Some(p) = minor.finish() {
        stroke(pix, &p, muted, ctx.alpha * 0.7, s, Line::ROUND_ENDS, t);
    }
    if let Some(p) = major.finish() {
        stroke(pix, &p, cyan(ctx), ctx.alpha, 1.5 * s, Line::ROUND_ENDS, t);
    }
    // Um ponteiro curto em cada item, por dentro das marcas; no visual original, na borda do
    // furo, onde as fatias não o cobrem.
    let pin_r = if slices(ctx) {
        (ctx.inner - 6.0 * s).max(0.0)
    } else {
        r - 16.0 * s
    };
    let mut pins = PathBuilder::new();
    for item in ctx.items {
        let a = item.angle;
        pins.push_circle(cx + pin_r * a.cos(), cy + pin_r * a.sin(), 1.8 * s);
    }
    if let Some(p) = pins.finish() {
        fill(pix, &p, ctx.theme.palette.accent, ctx.alpha, t);
    }
    true
}

/// Anel A: a faixa lisa, com um fio ciano em cada borda.
fn rimmed_band(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (inner, outer) = ring_band(ctx);
    if let Some(p) = band_path(ctx, inner, outer) {
        fill_even_odd(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
    let mut edges = PathBuilder::new();
    for r in [outer - 0.5 * s, inner + 0.5 * s] {
        if let Some(p) = plate_path(ctx, r) {
            edges.push_path(&p);
        }
    }
    if let Some(p) = edges.finish() {
        stroke(pix, &p, cyan(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    // A faixa preenche os vãos entre as fatias: um fio neles os mantém à vista.
    seams(pix, ctx, (inner, outer), 0.45, t);
    true
}

/// Anel B: radar, com tracinhos de grau na borda de fora e a varredura parada no alto.
fn radar(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let (inner, outer) = ring_band(ctx);
    if let Some(p) = band_path(ctx, inner, outer) {
        fill_even_odd(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
    let accent = ctx.theme.palette.accent;
    // A varredura: um setor que esmaece para trás, do item zero até 70° antes dele.
    for k in 0..7 {
        let a1 = -FRAC_PI_2 - k as f32 * 10f32.to_radians();
        let a0 = a1 - 10f32.to_radians();
        if let Some(p) = wedge(cx, cy, inner, outer, a0, a1) {
            fill(
                pix,
                &p,
                accent,
                ctx.alpha * 0.32 * (1.0 - k as f32 / 7.0),
                t,
            );
        }
    }
    // Tracinhos a cada 5°, mais longos a cada 45°.
    let mut ticks = PathBuilder::new();
    for k in 0..72 {
        let a = k as f32 * TAU / 72.0 - FRAC_PI_2;
        let len = if k % 9 == 0 { 9.0 } else { 4.0 } * s;
        let r = outer - 1.5 * s;
        ticks.move_to(cx + r * a.cos(), cy + r * a.sin());
        ticks.line_to(cx + (r - len) * a.cos(), cy + (r - len) * a.sin());
    }
    if let Some(p) = ticks.finish() {
        stroke(pix, &p, cyan(ctx), ctx.alpha * 0.85, s, Line::ROUND_ENDS, t);
    }
    // O fio da borda de dentro e a linha da varredura.
    let mut lines = PathBuilder::new();
    if inner > 0.0 {
        lines.push_circle(cx, cy, inner + 0.5 * s);
    }
    lines.move_to(cx, cy - inner);
    lines.line_to(cx, cy - outer + 1.5 * s);
    if let Some(p) = lines.finish() {
        stroke(pix, &p, cyan(ctx), ctx.alpha, s, Line::ROUND_ENDS, t);
    }
    seams(pix, ctx, (inner, outer), 0.35, t);
    true
}

/// Anel C: dois trilhos finos, um de cada lado do círculo das pílulas, que correm por baixo
/// delas.
fn rails(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    // No visual original as fatias cobrem o círculo dos itens: os trilhos vão para as bordas.
    let (r0, r1) = if slices(ctx) {
        let r1 = (ctx.outer + 6.0 * s).min(ctx.max_radius() - 3.0 * s);
        ((ctx.inner - 5.0 * s).max(2.0 * s), r1)
    } else {
        let mid = item_radius(ctx);
        (mid - 10.0 * s, mid + 10.0 * s)
    };
    // O leito entre os trilhos, bem fraco.
    let mut bed = PathBuilder::new();
    bed.push_circle(cx, cy, r1);
    bed.push_circle(cx, cy, r0);
    if let Some(p) = bed.finish() {
        fill_even_odd(pix, &p, plate_color(ctx), ctx.alpha * 0.55, t);
    }
    // Dormentes: tracinhos curtos ligando os trilhos, a cada 6°.
    let mut ties = PathBuilder::new();
    for k in 0..60 {
        let a = k as f32 * TAU / 60.0;
        ties.move_to(cx + r0 * a.cos(), cy + r0 * a.sin());
        ties.line_to(cx + r1 * a.cos(), cy + r1 * a.sin());
    }
    if let Some(p) = ties.finish() {
        stroke(
            pix,
            &p,
            ctx.theme.palette.accent,
            ctx.alpha * 0.3,
            s,
            Line::ROUND_ENDS,
            t,
        );
    }
    let mut rails = PathBuilder::new();
    rails.push_circle(cx, cy, r0);
    rails.push_circle(cx, cy, r1);
    if let Some(p) = rails.finish() {
        glow(
            pix,
            &p,
            cyan(ctx),
            ctx.alpha,
            &[(4.0 * s, 0.18), (1.5 * s, 1.0)],
            t,
        );
    }
    true
}

/// Anel D: um arco por fatia, com vãos entre eles e o fio ciano por fora.
fn slice_arcs(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let (inner, outer) = ring_band(ctx);
    let half = step(ctx) / 2.0;
    let gap = (4.0 * s / outer.max(1.0)).max(3f32.to_radians());
    let mut body = PathBuilder::new();
    let mut rims = PathBuilder::new();
    for item in ctx.items {
        let (a0, a1) = (item.angle - half + gap, item.angle + half - gap);
        if let Some(p) = wedge(cx, cy, inner, outer, a0, a1) {
            body.push_path(&p);
        }
        if let Some(p) = arc(cx, cy, outer - 1.5 * s, a0, a1) {
            rims.push_path(&p);
        }
    }
    if let Some(p) = body.finish() {
        fill(pix, &p, plate_color(ctx), ctx.alpha, t);
    }
    if let Some(p) = rims.finish() {
        stroke(pix, &p, cyan(ctx), ctx.alpha, 2.0 * s, Line::ROUND_ENDS, t);
    }
    true
}

/// Pílulas B: constelação. Uma linha fina do centro a cada pílula, as pílulas ligadas em
/// volta e uma estrela no centro e no meio de cada linha.
fn constellation(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let accent = cyan(ctx);
    // As estrelas: as pílulas ou, no visual original (onde as fatias as cobririam), pontos
    // logo por fora de cada fatia.
    let slices = slices(ctx);
    let rim = (ctx.outer + ctx.max_radius()) / 2.0;
    let points: Vec<(f32, f32)> = ctx
        .items
        .iter()
        .map(|item| {
            if slices {
                (cx + rim * item.angle.cos(), cy + rim * item.angle.sin())
            } else {
                item.center
            }
        })
        .collect();
    let mut spokes = PathBuilder::new();
    let mut stars = PathBuilder::new();
    stars.push_circle(cx, cy, 2.5 * s);
    for &(x, y) in &points {
        spokes.move_to(cx, cy);
        spokes.line_to(x, y);
        let (mx, my) = ((cx + x) / 2.0, (cy + y) / 2.0);
        stars.push_circle(mx, my, 1.6 * s);
        if slices {
            stars.push_circle(x, y, 2.2 * s);
        }
    }
    if let Some(p) = spokes.finish() {
        stroke(pix, &p, accent, ctx.alpha * 0.55, s, Line::ROUND_ENDS, t);
    }
    // O contorno da constelação, mais fraco e tracejado.
    let mut hull = PathBuilder::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 {
            hull.move_to(x, y);
        } else {
            hull.line_to(x, y);
        }
    }
    hull.close();
    if let Some(p) = hull.finish() {
        stroke(
            pix,
            &p,
            accent,
            ctx.alpha * 0.45,
            s,
            Line::dashed(&[2.0 * s, 4.0 * s]),
            t,
        );
    }
    // No visual original, as linhas do centro ficam atrás das fatias: uma constelação menor
    // se repete no furo, onde se vê, com uma estrela por item.
    if slices && ctx.inner > 16.0 * s {
        let r = ctx.inner * 0.62;
        let small: Vec<(f32, f32)> = ctx
            .items
            .iter()
            .map(|item| (cx + r * item.angle.cos(), cy + r * item.angle.sin()))
            .collect();
        let mut lines = PathBuilder::new();
        for (i, &(x, y)) in small.iter().enumerate() {
            lines.move_to(cx, cy);
            lines.line_to(x, y);
            let (nx, ny) = small[(i + 1) % small.len()];
            lines.move_to(x, y);
            lines.line_to(nx, ny);
            stars.push_circle(x, y, 1.6 * s);
        }
        if let Some(p) = lines.finish() {
            stroke(pix, &p, accent, ctx.alpha * 0.5, s, Line::ROUND_ENDS, t);
        }
    }
    if let Some(p) = stars.finish() {
        glow(pix, &p, accent, ctx.alpha, &[(4.0 * s, 0.25)], t);
        fill(pix, &p, lighten(accent, 0.5), ctx.alpha, t);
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
    if (mode, letter) != (BackdropMode::Pilulas, VariantLetter::C) {
        return false;
    }
    halo(pix, ctx, pill, t);
    true
}

/// Pílulas C: um halo ciano atrás da pílula, com o brilho mais forte no meio.
fn halo(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let c = cyan(ctx);
    let item = pill.geom(ctx);
    for (spread, a) in [(9.0, 0.10), (6.0, 0.16), (3.5, 0.26), (1.5, 0.40)] {
        if let Some(p) = item_shape(ctx, &item, spread * s) {
            fill(pix, &p, c, ctx.alpha * a, t);
        }
    }
    // Um brilho mais forte no centro do halo, para ele não parecer só uma sombra.
    if let Some(p) = item_shape(ctx, &item, 0.0) {
        let r = item.size.0.max(item.size.1);
        let stops = [(0.0, tone(c, 0.35)), (1.0, tone(c, 0.0))];
        fill_radial(pix, &p, item.center, r, &stops, ctx.alpha, t);
    }
}

/// Pílulas D: trilho pontilhado no círculo das pílulas, que aparece nos vãos (no visual
/// original, que não tem vãos, por fora das fatias).
fn dotted_track(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) -> bool {
    if ctx.items.is_empty() {
        return false;
    }
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let r = if slices(ctx) {
        (ctx.outer + ctx.max_radius()) / 2.0
    } else {
        item_radius(ctx)
    };
    let n = ((TAU * r) / (8.0 * s)).floor().max(8.0) as usize;
    let mut dots = PathBuilder::new();
    for k in 0..n {
        let a = k as f32 * TAU / n as f32 - FRAC_PI_2;
        let big = k % 4 == 0;
        dots.push_circle(
            cx + r * a.cos(),
            cy + r * a.sin(),
            if big { 1.8 } else { 1.1 } * s,
        );
    }
    if let Some(p) = dots.finish() {
        fill(pix, &p, cyan(ctx), ctx.alpha * 0.9, t);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::family_check::assert_variants_distinct;

    #[test]
    fn toolbox_variants_are_distinct() {
        assert_variants_distinct("toolbox");
    }
}
