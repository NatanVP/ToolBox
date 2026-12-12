//! Fundos do Bauhaus: geometria pura, as três primárias, preto e o papel creme.
//!
//! - Disco: A o genérico · B quadrantes em cores primárias · C círculo, semicírculo e uma
//!   barra preta cruzando · D anéis concêntricos alternando as cores.
//! - Anel: A anel preto grosso · B três arcos, vermelho, amarelo e azul · C moldura quadrada
//!   com os cantos marcados · D círculos, quadrados e triângulos alternados.
//! - Pílulas: A sombra preta deslocada (vai com cada pílula) · B uma forma de cor atrás de
//!   cada pílula · C linhas pretas grossas radiais, em composição · D um grande arco
//!   atravessando por trás.
//!
//! As primárias vêm de `item.fill` do tema ([`swatches`]); o preto é `palette.text` e o
//! papel, `palette.background`.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use tiny_skia::{PathBuilder, PixmapMut, Rect, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, Theme, VariantLetter};

use super::shapes::{
    Line, annulus, circle, circle_slab, fill_even_odd, gap_angles, item_fill, item_half,
    item_outline, item_radius, mix, noise, other_than, pick, polar, polyline, regular, step,
    stroke, swatches,
};
use super::{BackdropCtx, PillBox, each_pill, ring_band};
use crate::skin::{fill, wedge};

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
        (Disco, B) => quadrants(pix, ctx, t),
        (Disco, C) => circle_and_bar(pix, ctx, t),
        (Disco, D) => target(pix, ctx, t),
        (Anel, A) => black_ring(pix, ctx, t),
        (Anel, B) => three_arcs(pix, ctx, t),
        (Anel, C) => square_frame(pix, ctx, t),
        (Anel, D) => shape_ring(pix, ctx, t),
        (Pilulas, A) => {
            each_pill(ctx, |pill| pill_shadow(pix, ctx, pill, t));
        }
        (Pilulas, B) => {
            each_pill(ctx, |pill| color_shape(pix, ctx, pill, t));
        }
        (Pilulas, C) => radial_lines(pix, ctx, t),
        (Pilulas, D) => great_arc(pix, ctx, t),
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
    use VariantLetter::{A, B};
    match (mode, letter) {
        (BackdropMode::Pilulas, A) => pill_shadow(pix, ctx, pill, t),
        (BackdropMode::Pilulas, B) => color_shape(pix, ctx, pill, t),
        _ => return false,
    }
    true
}

/// Vermelho, azul e amarelo do tema (as três primeiras de [`swatches`]).
fn primaries(theme: &Theme) -> [Rgba; 3] {
    let sw = swatches(theme);
    [pick(&sw, 0), pick(&sw, 1), pick(&sw, 2)]
}

/// Disco B: quatro quadrantes, três primárias e o papel. As divisas caem nos vãos (meio
/// passo girado), e cada quadrante evita as cores das pílulas que ficam nele, para nenhuma
/// sumir.
fn quadrants(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let [red, blue, yellow] = primaries(ctx.theme);
    let (c, r, a) = (ctx.center, ctx.plate, ctx.alpha);
    let mut free = vec![red, yellow, blue, p.background];
    let start = -FRAC_PI_2 + step(ctx) / 2.0;
    for q in 0..4 {
        let a0 = start + q as f32 * FRAC_PI_2;
        let inside: Vec<Rgba> = ctx
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| (it.angle - a0).rem_euclid(TAU) < FRAC_PI_2)
            .filter_map(|(i, _)| item_fill(ctx.theme, i))
            .collect();
        let color = other_than(&free, &inside);
        free.retain(|f| *f != color);
        if let Some(w) = wedge(c.0, c.1, 0.0, r, a0, a0 + FRAC_PI_2) {
            fill(pix, &w, color, a, t);
        }
    }
    if let Some(edge) = circle(c, r - 2.0 * ctx.scale) {
        stroke(pix, &edge, p.text, a, 4.0 * ctx.scale, Line::SHARP, t);
    }
}

/// Disco C: disco de papel, semicírculo amarelo embaixo, círculo vermelho no alto e uma
/// barra preta cruzando na diagonal. As pílulas correm num canal de papel que corta o
/// semicírculo: as de baixo não somem no amarelo.
fn circle_and_bar(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let [red, blue, yellow] = primaries(ctx.theme);
    let (s, a, c, r) = (ctx.scale, ctx.alpha, ctx.center, ctx.plate);
    let paper = mix(p.background, p.text, 0.06);
    if let Some(disc) = circle(c, r) {
        fill(pix, &disc, paper, a, t);
    }
    if let Some(half) = circle_slab(c, r, 0.0, r) {
        fill(pix, &half, yellow, a, t);
    }
    let (ir, half) = (item_radius(ctx), item_half(ctx));
    if let Some(channel) = annulus(c, ir - half - 6.0 * s, ir + half + 6.0 * s) {
        fill_even_odd(pix, &channel, paper, a, t);
    }
    // O círculo e o ponto ficam por dentro das pílulas, onde aparecem.
    if let Some(sun) = circle((c.0 - 0.2 * r, c.1 - 0.2 * r), 0.2 * r) {
        fill(pix, &sun, red, a, t);
    }
    if let Some(dot) = circle((c.0 + 0.26 * r, c.1 - 0.3 * r), 0.07 * r) {
        fill(pix, &dot, blue, a, t);
    }
    // A barra: fatia fina do disco, girada 30°.
    let th = 7.0 * s;
    let tilt = t.pre_concat(Transform::from_rotate_at(-30.0, c.0, c.1));
    if let Some(bar) = circle_slab(c, r - 1.0 * s, -th, th) {
        fill(pix, &bar, p.text, a, tilt);
    }
}

/// Disco D: anéis concêntricos, vermelho, papel, amarelo, papel, azul, até o centro preto.
fn target(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let [red, blue, yellow] = primaries(ctx.theme);
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let colors = [red, p.background, yellow, p.background, blue, p.background];
    let w = 13.0 * s;
    let mut r = ctx.plate;
    let mut j = 0;
    while r > w {
        if let Some(disc) = circle(c, r) {
            fill(pix, &disc, colors[j % colors.len()], a, t);
        }
        r -= w;
        j += 1;
    }
    if let Some(core) = circle(c, r.max(4.0 * s)) {
        fill(pix, &core, p.text, a, t);
    }
}

/// Anel A: um anel preto grosso no círculo dos itens; as pílulas ficam por cima, como contas.
fn black_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let s = ctx.scale;
    let ir = item_radius(ctx);
    let w = 14.0 * s;
    if let Some(ring) = annulus(ctx.center, ir - w, ir + w) {
        fill_even_odd(pix, &ring, ctx.theme.palette.text, ctx.alpha, t);
    }
}

/// Anel B: três arcos grossos, vermelho, amarelo e azul, com vãos entre eles.
fn three_arcs(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let [red, blue, yellow] = primaries(ctx.theme);
    let s = ctx.scale;
    let (ir, half) = (item_radius(ctx), item_half(ctx));
    // Os arcos vão por fora: só a borda de fora das pílulas fica sobre eles, e nenhuma some
    // num arco da própria cor.
    let inner = ir + 0.55 * half;
    let outer = (ir + half + 12.0 * s).min(ctx.max_radius() - 2.0 * s);
    let gap = 0.16;
    let third = TAU / 3.0;
    for (k, color) in [red, yellow, blue].into_iter().enumerate() {
        let a0 = -FRAC_PI_2 + k as f32 * third + gap / 2.0;
        let a1 = a0 + third - gap;
        if let Some(w) = wedge(ctx.center.0, ctx.center.1, inner, outer, a0, a1) {
            fill(pix, &w, color, ctx.alpha, t);
        }
    }
}

/// Anel C: moldura quadrada preta com um bloco de cor em cada canto.
fn square_frame(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let [red, blue, yellow] = primaries(ctx.theme);
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (_, ro) = ring_band(ctx);
    let h = ro;
    let line = 5.0 * s;
    let mut pb = PathBuilder::new();
    for hh in [h, h - line] {
        if let Some(r) = Rect::from_xywh(c.0 - hh, c.1 - hh, 2.0 * hh, 2.0 * hh) {
            pb.push_rect(r);
        }
    }
    if let Some(frame) = pb.finish() {
        fill_even_odd(pix, &frame, p.text, a, t);
    }
    // Blocos nos cantos, cada um de uma cor; o quarto é preto.
    let side = 22.0 * s;
    for (k, color) in [red, yellow, blue, p.text].into_iter().enumerate() {
        let (sx, sy) = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)][k];
        let x = if sx < 0.0 { c.0 - h } else { c.0 + h - side };
        let y = if sy < 0.0 { c.1 - h } else { c.1 + h - side };
        if let Some(r) = Rect::from_xywh(x, y, side, side) {
            fill(pix, &PathBuilder::from_rect(r), color, a, t);
        }
    }
    // Marcas no meio de cada lado, por dentro da moldura.
    let mut ticks = PathBuilder::new();
    for k in 0..4 {
        let ang = k as f32 * FRAC_PI_2;
        let (x0, y0) = polar(c, h - line, ang);
        let (x1, y1) = polar(c, h - line - 10.0 * s, ang);
        ticks.move_to(x0, y0);
        ticks.line_to(x1, y1);
    }
    if let Some(ticks) = ticks.finish() {
        stroke(pix, &ticks, p.text, a, 3.0 * s, Line::SHARP, t);
    }
}

/// Anel D: círculos, quadrados e triângulos alternados, numa fileira por dentro e outra por
/// fora das pílulas.
fn shape_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let colors = primaries(ctx.theme);
    let s = ctx.scale;
    let (ri, ro) = ring_band(ctx);
    let size = 7.0 * s;
    for (row, r) in [ri + size, ro - size].into_iter().enumerate() {
        let n = (TAU * r / (26.0 * s)).floor().max(3.0) as usize;
        for j in 0..n {
            let ang = (j as f32 + 0.5 * row as f32) * TAU / n as f32;
            let c = polar(ctx.center, r, ang);
            let color = colors[(j + j / 3 + row) % 3];
            let path = match j % 3 {
                0 => circle(c, size),
                1 => regular(c, size * 1.25, 4, ang + FRAC_PI_4),
                _ => regular(c, size * 1.2, 3, ang),
            };
            if let Some(path) = path {
                fill(pix, &path, color, ctx.alpha, t);
            }
        }
    }
}

/// Pílulas A: sombra preta deslocada na diagonal, dura, na forma da pílula. O menu a desenha
/// com o movimento e o foco da pílula ([`super::pill_shadow`]).
fn pill_shadow(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let (theme, scale, alpha) = (ctx.theme, ctx.scale, ctx.alpha);
    if let Some(path) = item_outline(theme, pill.index, pill.center, pill.size, 0.0) {
        let k = 7.0 * scale;
        fill(
            pix,
            &path,
            theme.palette.text,
            alpha,
            t.pre_translate(-k, k),
        );
    }
}

/// Pílulas B: atrás da pílula, uma forma de outra primária, deslocada para fora.
fn color_shape(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let i = pill.index;
    let item = pill.geom(ctx);
    let half = item.size.0.max(item.size.1) / 2.0;
    let lim = ctx.max_radius() - 3.0 * s;
    // Gira a lista para cada item escolher uma cor diferente da vizinha.
    let mut order = primaries(ctx.theme);
    order.rotate_left((i + 1) % 3);
    let avoid: Vec<Rgba> = item_fill(ctx.theme, i).into_iter().collect();
    let color = other_than(&order, &avoid);
    let c = polar(item.center, 0.75 * half, item.angle);
    let far = (c.0 - ctx.center.0).hypot(c.1 - ctx.center.1);
    let r = (0.95 * half).min((lim - far) / 1.3);
    let path = match i % 3 {
        0 => regular(c, r * 1.25, 4, item.angle + FRAC_PI_4 + 0.2),
        1 => circle(c, r),
        _ => regular(c, r * 1.3, 3, item.angle),
    };
    if let Some(path) = path {
        fill(pix, &path, color, ctx.alpha, t);
    }
}

/// Pílulas C: linhas pretas grossas e finas saindo do centro pelos vãos, de comprimentos
/// diferentes, com um ponto vermelho e um quadrado amarelo nas pontas.
fn radial_lines(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let [red, _, yellow] = primaries(ctx.theme);
    let (s, a) = (ctx.scale, ctx.alpha);
    let ir = item_radius(ctx);
    let half = item_half(ctx);
    let lim = ctx.max_radius() - 6.0 * s;
    for (i, gap) in gap_angles(ctx) {
        let j = i as u32;
        let r0 = (26.0 + 22.0 * noise(j, 61)) * s;
        let r1 = (ir + half + (4.0 + 22.0 * noise(j, 62)) * s).min(lim);
        let w = if i % 3 == 0 { 3.0 } else { 7.0 } * s;
        if let Some(line) = polyline([polar(ctx.center, r0, gap), polar(ctx.center, r1, gap)]) {
            stroke(pix, &line, p.text, a, w, Line::SHARP, t);
        }
        let end = polar(ctx.center, r1, gap);
        match i % 4 {
            1 => {
                if let Some(dot) = circle(end, 6.0 * s) {
                    fill(pix, &dot, red, a, t);
                }
            }
            3 => {
                if let Some(sq) = regular(end, 7.0 * s, 4, gap + FRAC_PI_4) {
                    fill(pix, &sq, yellow, a, t);
                }
            }
            _ => {}
        }
    }
}

/// Pílulas D: um grande arco vermelho, com um fino preto ao lado, atravessando por trás do
/// menu, de um canto a outro. Só o trecho que cabe no tile é desenhado.
fn great_arc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let [red, blue, _] = primaries(ctx.theme);
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let lim = ctx.max_radius();
    // O centro do arco fica fora, embaixo à esquerda; o arco passa perto do centro do menu.
    let o = (c.0 - 0.75 * lim, c.1 + 0.75 * lim);
    for (rho, w, color) in [
        (1.0 * lim, 20.0 * s, red),
        (1.0 * lim + 22.0 * s, 5.0 * s, p.text),
    ] {
        if let Some(path) = arc_inside(c, lim - w / 2.0 - 2.0 * s, o, rho) {
            stroke(pix, &path, color, a, w, Line::SHARP, t);
        }
    }
    // Um círculo azul onde o arco nasce.
    let start = arc_points(c, lim - 14.0 * s, o, lim);
    if let Some(&first) = start.first()
        && let Some(dot) = circle(first, 9.0 * s)
    {
        fill(pix, &dot, blue, a, t);
    }
}

/// Pontos do maior trecho contínuo do círculo `(o, rho)` que fica a até `lim` de `c`.
fn arc_points(c: (f32, f32), lim: f32, o: (f32, f32), rho: f32) -> Vec<(f32, f32)> {
    let steps = 360;
    let pts: Vec<(f32, f32)> = (0..steps)
        .map(|j| polar(o, rho, j as f32 / steps as f32 * TAU))
        .collect();
    let inside = |q: &(f32, f32)| (q.0 - c.0).hypot(q.1 - c.1) <= lim;
    // Começa num ponto de fora para o trecho não ficar partido na volta.
    let Some(start) = pts.iter().position(|q| !inside(q)) else {
        return pts;
    };
    let mut best: Vec<(f32, f32)> = Vec::new();
    let mut run: Vec<(f32, f32)> = Vec::new();
    for k in 0..steps {
        let q = pts[(start + k) % steps];
        if inside(&q) {
            run.push(q);
        } else if !run.is_empty() {
            if run.len() > best.len() {
                best = std::mem::take(&mut run);
            }
            run.clear();
        }
    }
    if run.len() > best.len() {
        best = run;
    }
    best
}

/// Como [`arc_points`], já como caminho.
fn arc_inside(c: (f32, f32), lim: f32, o: (f32, f32), rho: f32) -> Option<tiny_skia::Path> {
    let pts = arc_points(c, lim, o, rho);
    if pts.len() < 2 {
        return None;
    }
    polyline(pts)
}

#[cfg(test)]
mod tests {
    #[test]
    fn bauhaus_variants_are_distinct() {
        super::super::family_check::assert_variants_distinct("bauhaus");
    }
}
