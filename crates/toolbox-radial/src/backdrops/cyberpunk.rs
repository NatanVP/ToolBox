//! Fundos do Cyberpunk: HUD neon, mira e circuito impresso, nas cores do tema.
//!
//! - Disco: A o genérico · B HUD com cantoneiras e graduação · C grade hexagonal com células
//!   acesas · D linhas de varredura com colunas de dados.
//! - Anel: A anel HUD segmentado, com falhas · B anel de hexágonos · C dois arcos
//!   assimétricos com cortes, como uma mira · D trilhas de circuito impresso.
//! - Pílulas: A brilho neon no recorte chanfrado · B colchetes de mira em volta de cada
//!   pílula (as duas vão com cada pílula) · C trilhas ligando as pílulas ao centro · D códigos minúsculos
//!   junto às pílulas.
//!
//! Neon é `palette.border` (ciano), destaque é `palette.accent` (amarelo), o fundo escuro é
//! `palette.background` e os painéis, `palette.surface`.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use tiny_skia::{PathBuilder, PixmapMut, Rect, Transform};
use toolbox_core::theme::{BackdropMode, VariantLetter};

use super::shapes::{
    Line, annulus, arc_line, circle, circle_slab, closed, fill_even_odd, gap_angles, item_half,
    item_outline, item_radius, mix, noise, polar, polyline, regular, stroke,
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
        (Disco, B) => hud_disc(pix, ctx, t),
        (Disco, C) => hex_disc(pix, ctx, t),
        (Disco, D) => scan_disc(pix, ctx, t),
        (Anel, A) => glitch_ring(pix, ctx, t),
        (Anel, B) => hex_ring(pix, ctx, t),
        (Anel, C) => scope_ring(pix, ctx, t),
        (Anel, D) => circuit_ring(pix, ctx, t),
        (Pilulas, A) => return each_pill(ctx, |pill| neon(pix, ctx, pill, t)),
        (Pilulas, B) => return each_pill(ctx, |pill| brackets(pix, ctx, pill, t)),
        (Pilulas, C) => traces_to_center(pix, ctx, t),
        (Pilulas, D) => codes(pix, ctx, t),
    }
    true
}

/// O que vai atrás da pílula `pill` nas versões por pílula ([`super::per_pill`]); `false`
/// nas outras (o menu põe a sombra genérica).
pub(super) fn draw_pill(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    pill: PillBox,
    t: Transform,
) -> bool {
    match (mode, letter) {
        (BackdropMode::Pilulas, VariantLetter::A) => neon(pix, ctx, pill, t),
        (BackdropMode::Pilulas, VariantLetter::B) => brackets(pix, ctx, pill, t),
        _ => return false,
    }
    true
}

/// O prato escuro dos discos, com a borda neon fina.
fn dark_plate(pix: &mut PixmapMut, ctx: &BackdropCtx, r: f32, t: Transform) {
    let p = &ctx.theme.palette;
    if let Some(disc) = circle(ctx.center, r) {
        fill(pix, &disc, p.background, 0.92 * ctx.alpha, t);
        stroke(
            pix,
            &disc,
            p.border,
            ctx.alpha,
            1.5 * ctx.scale,
            Line::SHARP,
            t,
        );
    }
}

/// Disco B: HUD, prato escuro com graduação na borda, um anel interno em segmentos e quatro
/// cantoneiras amarelas.
fn hud_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let r = ctx.plate - 2.0 * s;
    dark_plate(pix, ctx, r, t);
    // Graduação: um traço a cada 5°, maior a cada 30°.
    let mut ticks = PathBuilder::new();
    for j in 0..72 {
        let ang = j as f32 * TAU / 72.0;
        let len = if j % 6 == 0 { 9.0 } else { 4.0 } * s;
        let (x0, y0) = polar(c, r - 3.0 * s, ang);
        let (x1, y1) = polar(c, r - 3.0 * s - len, ang);
        ticks.move_to(x0, y0);
        ticks.line_to(x1, y1);
    }
    if let Some(ticks) = ticks.finish() {
        stroke(pix, &ticks, p.border, 0.8 * a, 1.2 * s, Line::SHARP, t);
    }
    // Anel interno em segmentos, como um mostrador.
    let inner = 0.4 * r;
    for k in 0..6 {
        let a0 = k as f32 * TAU / 6.0 + 0.08;
        if let Some(seg) = arc_line(c, inner, a0, a0 + TAU / 6.0 - 0.16) {
            stroke(pix, &seg, p.border, 0.6 * a, 2.0 * s, Line::SHARP, t);
        }
    }
    // Cantoneiras: um "L" em cada diagonal, dentro do prato.
    let d = 0.7 * r * FRAC_PI_4.cos();
    let len = 0.16 * r;
    let mut corners = PathBuilder::new();
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let (x, y) = (c.0 + sx * d, c.1 + sy * d);
        corners.move_to(x - sx * len, y);
        corners.line_to(x, y);
        corners.line_to(x, y - sy * len);
    }
    if let Some(corners) = corners.finish() {
        stroke(pix, &corners, p.accent, a, 3.0 * s, Line::SHARP, t);
    }
}

/// Disco C: grade hexagonal neon, com algumas células acesas.
fn hex_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let r = ctx.plate - 2.0 * s;
    dark_plate(pix, ctx, r, t);
    // Hexágonos de ponta para cima, lado `h`, em fileiras desencontradas.
    let h = 13.0 * s;
    let (dx, dy) = (3f32.sqrt() * h, 1.5 * h);
    let rows = (r / dy).ceil() as i32 + 1;
    let cols = (r / dx).ceil() as i32 + 1;
    let mut grid = PathBuilder::new();
    let mut lit = PathBuilder::new();
    let mut j = 0u32;
    for row in -rows..=rows {
        let shift = if row.rem_euclid(2) == 0 {
            0.0
        } else {
            dx / 2.0
        };
        for col in -cols..=cols {
            let (x, y) = (col as f32 * dx + shift, row as f32 * dy);
            if x.hypot(y) + h > r - 4.0 * s {
                continue;
            }
            j += 1;
            if let Some(hex) = regular((c.0 + x, c.1 + y), h - 1.0 * s, 6, -FRAC_PI_2) {
                grid.push_path(&hex);
                if noise(j, 71) < 0.12 {
                    lit.push_path(&hex);
                }
            }
        }
    }
    if let Some(lit) = lit.finish() {
        fill(pix, &lit, p.accent, 0.28 * a, t);
    }
    if let Some(grid) = grid.finish() {
        stroke(pix, &grid, p.border, 0.45 * a, 1.0 * s, Line::SHARP, t);
    }
}

/// Disco D: linhas de varredura finas, uma faixa clara de varredura e fileiras de "dados"
/// (barrinhas de comprimentos variados, como texto rolando).
fn scan_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let r = ctx.plate - 2.0 * s;
    dark_plate(pix, ctx, r, t);
    let mut lines = PathBuilder::new();
    let mut y = -r + 3.0 * s;
    while y < r {
        if let Some(slab) = circle_slab(c, r - 2.0 * s, y, y + 1.0 * s) {
            lines.push_path(&slab);
        }
        y += 3.0 * s;
    }
    if let Some(lines) = lines.finish() {
        fill(pix, &lines, p.border, 0.16 * a, t);
    }
    if let Some(band) = circle_slab(c, r - 2.0 * s, -0.38 * r, -0.3 * r) {
        fill(pix, &band, p.border, 0.3 * a, t);
    }
    // Dados: fileiras de barrinhas, cada uma com até quatro "palavras".
    let mut words = PathBuilder::new();
    let mut hot = PathBuilder::new();
    let mut k = 0u32;
    let mut y = -r + 10.0 * s;
    while y < r - 10.0 * s {
        let half = (r * r - y * y).max(0.0).sqrt() - 10.0 * s;
        let mut x = -half;
        for _ in 0..4 {
            k += 1;
            let w = (6.0 + 22.0 * noise(k, 72)) * s;
            if x + w > half {
                break;
            }
            if let Some(rect) = Rect::from_xywh(c.0 + x, c.1 + y, w, 2.0 * s) {
                if noise(k, 73) < 0.1 {
                    hot.push_rect(rect);
                } else {
                    words.push_rect(rect);
                }
            }
            x += w + (4.0 + 6.0 * noise(k, 74)) * s;
        }
        y += 7.0 * s;
    }
    if let Some(words) = words.finish() {
        fill(pix, &words, p.border, 0.35 * a, t);
    }
    if let Some(hot) = hot.finish() {
        fill(pix, &hot, p.accent, 0.8 * a, t);
    }
}

/// Anel A: faixa escura com segmentos neon, alguns deslocados, apagados ou amarelos: as
/// falhas do HUD.
fn glitch_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (ri, ro) = ring_band(ctx);
    if let Some(band) = annulus(c, ri, ro) {
        // O fundo escuro, e não `surface`, a cor das pílulas: elas sumiriam na faixa.
        fill_even_odd(pix, &band, p.background, 0.92 * a, t);
    }
    for r in [ri + 1.0 * s, ro - 1.0 * s] {
        if let Some(edge) = circle(c, r) {
            stroke(pix, &edge, p.border, 0.7 * a, 1.2 * s, Line::SHARP, t);
        }
    }
    let n = 40u32;
    let w = TAU / n as f32;
    for row in 0..2u32 {
        let r = if row == 0 { ro - 6.0 * s } else { ri + 6.0 * s };
        for j in 0..n {
            let id = j + row * n;
            // A falha: o segmento some ou pula para fora.
            let glitch = noise(id, 75);
            if glitch < 0.08 {
                continue;
            }
            let jump = if glitch > 0.9 { 3.0 * s } else { 0.0 };
            let jump = if row == 0 { -jump } else { jump };
            let color = if noise(id, 76) < 0.12 {
                p.accent
            } else {
                p.border
            };
            let a0 = j as f32 * w + 0.03;
            if let Some(seg) = arc_line(c, r + jump, a0, a0 + w * 0.7) {
                stroke(pix, &seg, color, a, 3.0 * s, Line::SHARP, t);
            }
        }
    }
}

/// Anel B: favo de hexágonos em duas fileiras desencontradas ao longo da faixa.
fn hex_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (ri, ro) = ring_band(ctx);
    let h = (ro - ri) / 4.2;
    let mut grid = PathBuilder::new();
    let mut cells = PathBuilder::new();
    let mut lit = PathBuilder::new();
    for (row, r) in [ri + 1.1 * h, ro - 1.1 * h].into_iter().enumerate() {
        let n = (TAU * r / (3f32.sqrt() * h)).floor().max(6.0) as u32;
        for j in 0..n {
            let ang = (j as f32 + 0.5 * row as f32) * TAU / n as f32;
            let Some(hex) = regular(polar(c, r, ang), h - 0.8 * s, 6, ang) else {
                continue;
            };
            grid.push_path(&hex);
            if noise(j + 100 * row as u32, 77) < 0.15 {
                lit.push_path(&hex);
            } else {
                cells.push_path(&hex);
            }
        }
    }
    if let Some(cells) = cells.finish() {
        // Escuras como o prato (as pílulas são `surface` e sumiriam nelas).
        fill(pix, &cells, p.background, 0.92 * a, t);
    }
    if let Some(lit) = lit.finish() {
        fill(pix, &lit, mix(p.border, p.background, 0.55), a, t);
    }
    if let Some(grid) = grid.finish() {
        stroke(pix, &grid, p.border, 0.8 * a, 1.2 * s, Line::SHARP, t);
    }
}

/// Anel C: mira, um arco longo por fora com cortes e um curto por dentro, do lado oposto,
/// mais as marcas da cruz nas diagonais e triângulos de pontaria.
fn scope_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (ri, ro) = ring_band(ctx);
    let deg = |d: f32| d.to_radians();
    // O arco de fora: de 200° a 430°, cortado em três.
    let outer = ro - 6.0 * s;
    for (a0, a1) in [(200.0, 280.0), (288.0, 330.0), (338.0, 430.0)] {
        if let Some(arc) = arc_line(c, outer, deg(a0), deg(a1)) {
            stroke(pix, &arc, p.accent, a, 5.0 * s, Line::SHARP, t);
        }
    }
    // O de dentro, curto, do outro lado, ciano.
    let inner = ri + 4.0 * s;
    for (a0, a1) in [(20.0, 95.0), (103.0, 150.0)] {
        if let Some(arc) = arc_line(c, inner, deg(a0), deg(a1)) {
            stroke(pix, &arc, p.border, a, 4.0 * s, Line::SHARP, t);
        }
    }
    // Um fio fino fechando o círculo de fora.
    if let Some(thin) = circle(c, ro - 1.0 * s) {
        stroke(pix, &thin, p.border, 0.5 * a, 1.0 * s, Line::SHARP, t);
    }
    // As marcas da cruz atravessando a faixa e um triângulo apontando para o centro.
    let mut marks = PathBuilder::new();
    for k in 0..4 {
        let ang = k as f32 * FRAC_PI_2 + FRAC_PI_4;
        let (x0, y0) = polar(c, ri, ang);
        let (x1, y1) = polar(c, ro - 1.0 * s, ang);
        marks.move_to(x0, y0);
        marks.line_to(x1, y1);
        let tip = polar(c, ri - 2.0 * s, ang);
        let (b1, b2) = (
            polar(c, ri - 11.0 * s, ang - 0.06),
            polar(c, ri - 11.0 * s, ang + 0.06),
        );
        if let Some(tri) = closed([tip, b1, b2]) {
            fill(pix, &tri, p.accent, a, t);
        }
    }
    if let Some(marks) = marks.finish() {
        stroke(pix, &marks, p.border, a, 2.0 * s, Line::SHARP, t);
    }
}

/// Anel D: trilhas de circuito impresso correndo pela faixa e mudando de pista em 45°, com
/// ilhas de solda nas pontas.
fn circuit_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let (ri, ro) = ring_band(ctx);
    let lanes: Vec<f32> = (0..5)
        .map(|k| ri + (ro - ri) * (0.12 + 0.19 * k as f32))
        .collect();
    let mut traces = PathBuilder::new();
    let mut pads = PathBuilder::new();
    let n = 14u32;
    for j in 0..n {
        let lane = (noise(j, 78) * lanes.len() as f32) as usize % lanes.len();
        let other = (lane + 1 + (noise(j, 79) * 3.0) as usize) % lanes.len();
        let (r1, r2) = (lanes[lane], lanes[other]);
        let start = j as f32 * TAU / n as f32 + noise(j, 80) * 0.2;
        let run = 0.25 + 0.2 * noise(j, 81);
        let mid = start + run / 2.0;
        // Mudança de pista em 45°: o avanço ao longo do círculo igual ao salto radial.
        let jog = (r2 - r1).abs() / r1.max(1.0);
        let rest = (run / 2.0 - jog).max(0.03);
        let steps = 10;
        let first =
            (0..=steps).map(|k| polar(c, r1, start + (mid - start) * k as f32 / steps as f32));
        let second = (0..=steps).map(|k| polar(c, r2, mid + jog + rest * k as f32 / steps as f32));
        let pts: Vec<(f32, f32)> = first.chain(second).collect();
        if let (Some(&from), Some(&to)) = (pts.first(), pts.last()) {
            pads.push_circle(from.0, from.1, 3.2 * s);
            pads.push_circle(to.0, to.1, 3.2 * s);
        }
        if let Some(path) = polyline(pts) {
            traces.push_path(&path);
        }
    }
    if let Some(traces) = traces.finish() {
        stroke(pix, &traces, p.border, 0.85 * a, 2.0 * s, Line::SHARP, t);
    }
    if let Some(pads) = pads.finish() {
        fill(pix, &pads, p.background, a, t);
        stroke(pix, &pads, p.accent, a, 1.6 * s, Line::SHARP, t);
    }
}

/// Pílulas A: brilho neon ciano em volta do recorte chanfrado da pílula e um contorno fino
/// amarelo deslocado, como um holograma fora de registro.
fn neon(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let (theme, s, a) = (ctx.theme, ctx.scale, ctx.alpha);
    let (i, c, sz) = (pill.index, pill.center, pill.size);
    let neon = theme.palette.border;
    for spread in [2.0, 4.5, 7.5] {
        if let Some(path) = item_outline(theme, i, c, sz, spread * s) {
            fill(pix, &path, neon, 0.14 * a, t);
        }
    }
    if let Some(path) = item_outline(theme, i, c, sz, 3.0 * s) {
        let k = 3.0 * s;
        let moved = t.pre_translate(k, -k);
        stroke(
            pix,
            &path,
            theme.palette.accent,
            0.9 * a,
            1.2 * s,
            Line::SHARP,
            moved,
        );
    }
}

/// Pílulas B: colchetes de mira nos quatro cantos da pílula e marcas no meio dos lados.
fn brackets(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a) = (ctx.scale, ctx.alpha);
    let d = pill.size.0.max(pill.size.1) / 2.0 + 6.0 * s;
    let len = 9.0 * s;
    let mut corners = PathBuilder::new();
    let mut ticks = PathBuilder::new();
    let (x, y) = pill.center;
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let (cx, cy) = (x + sx * d, y + sy * d);
        corners.move_to(cx - sx * len, cy);
        corners.line_to(cx, cy);
        corners.line_to(cx, cy - sy * len);
    }
    for (dx, dy) in [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)] {
        ticks.move_to(x + dx * (d + 1.0 * s), y + dy * (d + 1.0 * s));
        ticks.line_to(x + dx * (d + 6.0 * s), y + dy * (d + 6.0 * s));
    }
    if let Some(ticks) = ticks.finish() {
        stroke(pix, &ticks, p.border, a, 1.5 * s, Line::SHARP, t);
    }
    if let Some(corners) = corners.finish() {
        stroke(pix, &corners, p.accent, a, 2.5 * s, Line::SHARP, t);
    }
}

/// Pílulas C: um barramento circular perto do centro e uma trilha de cada pílula até ele,
/// com uma dobra de 45° no caminho.
fn traces_to_center(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let (s, a, c) = (ctx.scale, ctx.alpha, ctx.center);
    let ir = item_radius(ctx);
    let half = item_half(ctx);
    let bus = (ir - half) * 0.45;
    let mut traces = PathBuilder::new();
    let mut pads = PathBuilder::new();
    if let Some(ring) = circle(c, bus) {
        traces.push_path(&ring);
    }
    for (i, item) in ctx.items.iter().enumerate() {
        // Sai do barramento um pouco ao lado, dobra em 45° e chega reto na pílula.
        let off = if i % 2 == 0 { 0.18 } else { -0.18 };
        let knee_r = bus + (ir - half - bus) * 0.35;
        let start = polar(c, bus, item.angle + off);
        let knee = polar(c, knee_r, item.angle + off);
        let bend = polar(c, knee_r + knee_r * off.abs(), item.angle);
        let end = polar(c, ir - half - 2.0 * s, item.angle);
        if let Some(path) = polyline([start, knee, bend, end]) {
            traces.push_path(&path);
        }
        pads.push_circle(start.0, start.1, 2.8 * s);
        pads.push_circle(bend.0, bend.1, 2.0 * s);
    }
    if let Some(traces) = traces.finish() {
        stroke(pix, &traces, p.border, 0.85 * a, 2.0 * s, Line::SHARP, t);
    }
    if let Some(pads) = pads.finish() {
        fill(pix, &pads, p.accent, a, t);
    }
}

/// Glifos 3 × 5 dos códigos, linha a linha de cima para baixo (o valor 4 é a coluna da
/// esquerda, o 1, a da direita).
fn glyph(ch: char) -> [u8; 5] {
    match ch {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'x' => [0, 5, 2, 5, 0],
        _ => [0; 5],
    }
}

/// Texto em glifos 3 × 5 com a célula `cell`, a partir do canto de cima à esquerda.
fn bitmap_text(pb: &mut PathBuilder, text: &str, (x, y): (f32, f32), cell: f32) {
    for (k, ch) in text.chars().enumerate() {
        let gx = x + k as f32 * 4.0 * cell;
        for (row, bits) in glyph(ch).into_iter().enumerate() {
            for col in 0..3u8 {
                if bits & (4 >> col) == 0 {
                    continue;
                }
                let (cx, cy) = (gx + f32::from(col) * cell, y + row as f32 * cell);
                if let Some(r) = Rect::from_xywh(cx, cy, cell, cell) {
                    pb.push_rect(r);
                }
            }
        }
    }
}

/// Pílulas D: um código hexadecimal minúsculo em cima de cada pílula (o rótulo do tema fica
/// embaixo), com um fio até ela e um código de barras curto.
fn codes(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let p = &ctx.theme.palette;
    let (s, a) = (ctx.scale, ctx.alpha);
    let half = item_half(ctx);
    let cell = 1.3 * s;
    let mut text = PathBuilder::new();
    let mut bars = PathBuilder::new();
    let mut lines = PathBuilder::new();
    for (i, item) in ctx.items.iter().enumerate() {
        let j = i as u32;
        let hex = |salt: u32| char::from(HEX[(noise(j, salt) * 16.0) as usize % 16]);
        let code = format!("0x{}{}", hex(82), hex(83));
        let (x, y) = item.center;
        let top = y - half - 9.0 * cell;
        let left = x - half + 4.0 * s;
        bitmap_text(&mut text, &code, (left, top), cell);
        // Fio do código até o canto da pílula.
        lines.move_to(left - 3.0 * s, top);
        lines.line_to(left - 3.0 * s, y - half + 2.0 * s);
        // Código de barras à direita do texto.
        let mut bx = x + half - 16.0 * s;
        for k in 0..6u32 {
            let w = if noise(j * 8 + k, 84) < 0.4 { 2.0 } else { 1.0 } * s;
            if let Some(r) = Rect::from_xywh(bx, top, w, 5.0 * cell) {
                bars.push_rect(r);
            }
            bx += w + 1.2 * s;
        }
    }
    // Uma marquinha quadrada no meio de cada vão.
    let mut marks = PathBuilder::new();
    for (_, gap) in gap_angles(ctx) {
        let (x, y) = polar(ctx.center, item_radius(ctx), gap);
        if let Some(r) = Rect::from_xywh(x - 1.5 * s, y - 1.5 * s, 3.0 * s, 3.0 * s) {
            marks.push_rect(r);
        }
    }
    if let Some(lines) = lines.finish() {
        stroke(pix, &lines, p.border, 0.7 * a, 1.0 * s, Line::SHARP, t);
    }
    if let Some(bars) = bars.finish() {
        fill(pix, &bars, p.accent, 0.85 * a, t);
    }
    if let Some(marks) = marks.finish() {
        fill(pix, &marks, p.accent, a, t);
    }
    if let Some(text) = text.finish() {
        fill(pix, &text, p.border, a, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyberpunk_variants_are_distinct() {
        super::super::family_check::assert_variants_distinct("cyberpunk");
    }

    #[test]
    fn bitmap_text_draws_every_lit_cell() {
        let mut pb = PathBuilder::new();
        bitmap_text(&mut pb, "0x", (0.0, 0.0), 1.0);
        // "0" acende 12 células e "x", 5.
        let path = pb.finish().expect("caminho");
        assert_eq!(path.bounds().width(), 7.0);
        assert_eq!(glyph('0').iter().map(|b| b.count_ones()).sum::<u32>(), 12);
        assert_eq!(glyph('x').iter().map(|b| b.count_ones()).sum::<u32>(), 5);
    }
}
