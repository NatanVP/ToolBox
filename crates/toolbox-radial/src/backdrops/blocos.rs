//! Fundos do Blocos: peças de montar genéricas, vistas de cima, com pinos redondos.
//!
//! - Disco: A o genérico (o prato cinza do tema) · B placa redonda com pinos · C disco
//!   montado com peças 2 × 2 · D mosaico de ladrilhos lisos.
//! - Anel: A tijolos encaixados em duas fiadas · B placas cinza com pinos · C peças
//!   alternando as cores · D peças redondas 1 × 1.
//! - Pílulas: A tijolo com pinos em cima e a lateral embaixo · B sombra de bloco em 3D ·
//!   C pinos soltos entre as pílulas · D cada pílula sobre a própria placa. A, B e D vão
//!   com cada pílula; os pinos soltos do C ficam parados.
//!
//! As cores das peças vêm de `item.fill` ([`swatches`]); a placa é `ring.color` (ou
//! `palette.surface`). Fora do Disco A, a versão toma o lugar do prato do tema
//! ([`super::replaces_plate`]).

use std::f32::consts::{FRAC_PI_2, TAU};

use tiny_skia::{PathBuilder, PixmapMut, Rect, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, Theme, VariantLetter};

use super::shapes::{
    WHITE, circle, closed, gap_angles, item_half, item_outline, item_radius, mix, noise, pick,
    polar, swatches,
};
use super::{BackdropCtx, PillBox, each_pill, ring_band};
use crate::skin::{fill, rounded_rect, wedge};

/// Distância entre pinos, em px lógicos (o passo da peça).
const PITCH: f32 = 16.0;
/// Raio de um pino, em px lógicos.
const STUD: f32 = 5.0;

/// O desenho substitui o prato legado do tema (que seria opaco por cima dele) em todas as
/// versões, menos no Disco A, o visual de hoje.
pub(super) fn replaces_plate(mode: BackdropMode, letter: VariantLetter) -> bool {
    !(mode == BackdropMode::Disco && letter == VariantLetter::A)
}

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
        (Disco, B) => stud_plate(pix, ctx, t),
        (Disco, C) => built_disc(pix, ctx, t),
        (Disco, D) => mosaic(pix, ctx, t),
        (Anel, A) => brick_courses(pix, ctx, t),
        (Anel, B) => plate_ring(pix, ctx, t),
        (Anel, C) => color_pieces(pix, ctx, t),
        (Anel, D) => round_pieces(pix, ctx, t),
        (Pilulas, A) => return each_pill(ctx, |pill| brick(pix, ctx, pill, t)),
        (Pilulas, B) => return each_pill(ctx, |pill| block_volume(pix, ctx, pill, t)),
        (Pilulas, C) => loose_studs(pix, ctx, t),
        (Pilulas, D) => return each_pill(ctx, |pill| own_plate(pix, ctx, pill, t)),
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
    use VariantLetter::{A, B, D};
    match (mode, letter) {
        (BackdropMode::Pilulas, A) => brick(pix, ctx, pill, t),
        (BackdropMode::Pilulas, B) => block_volume(pix, ctx, pill, t),
        (BackdropMode::Pilulas, D) => own_plate(pix, ctx, pill, t),
        _ => return false,
    }
    true
}

/// A cor da peça da pílula `index`: a do item ou, sem ela, o destaque.
fn pill_color(theme: &Theme, index: usize) -> Rgba {
    theme
        .item
        .fill
        .get(index)
        .copied()
        .unwrap_or(theme.palette.accent)
}

/// Cores das pílulas em cima de algum dos pontos `pts`, com a folga do crescimento do foco e
/// da lateral da peça: a peça embaixo delas não pode ter a mesma cor (a pílula sumiria).
fn covering(ctx: &BackdropCtx, pts: &[(f32, f32)]) -> Vec<Rgba> {
    let grow = ctx.theme.item_focus.scale.max(1.0);
    let m = 4.0 * ctx.scale;
    ctx.items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            let (hw, hh) = (grow * it.size.0 / 2.0 + m, grow * it.size.1 / 2.0 + m);
            pts.iter()
                .any(|&(x, y)| (x - it.center.0).abs() <= hw && (y - it.center.1).abs() <= hh)
        })
        .map(|(i, _)| pill_color(ctx.theme, i))
        .collect()
}

/// A cor `i` de `sw` ou, se ela está em `avoid`, a próxima da lista que não está.
fn pick_avoiding(sw: &[Rgba], i: usize, avoid: &[Rgba]) -> Rgba {
    let rgb = |c: &Rgba| (c.r, c.g, c.b);
    (0..sw.len())
        .map(|k| pick(sw, i + k))
        .find(|c| !avoid.iter().any(|a| rgb(a) == rgb(c)))
        .unwrap_or_else(|| pick(sw, i))
}

/// Pontos de uma peça curva (bordas e meio, nos dois raios e no meio), para [`covering`].
fn arc_points(ctx: &BackdropCtx, r0: f32, r1: f32, a0: f32, a1: f32) -> Vec<(f32, f32)> {
    let mut pts = Vec::with_capacity(9);
    for r in [r0, (r0 + r1) / 2.0, r1] {
        for a in [a0, (a0 + a1) / 2.0, a1] {
            pts.push(polar(ctx.center, r, a));
        }
    }
    pts
}

/// Cinza da placa: a cor do prato do tema ou, sem ela, `palette.surface`.
fn plate_color(theme: &Theme) -> Rgba {
    if theme.ring.color.is_transparent() {
        theme.palette.surface
    } else {
        Rgba::new(
            theme.ring.color.r,
            theme.ring.color.g,
            theme.ring.color.b,
            255,
        )
    }
}

/// `c` na sombra (a lateral da peça).
fn shade(theme: &Theme, c: Rgba, k: f32) -> Rgba {
    mix(c, theme.palette.text, k)
}

/// Pinos de cor `color` nos centros dados: base escura e topo claro, um pouco acima.
fn studs(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    centers: &[(f32, f32)],
    r: f32,
    color: Rgba,
    t: Transform,
) {
    let mut base = PathBuilder::new();
    let mut top = PathBuilder::new();
    for &(x, y) in centers {
        base.push_circle(x, y, r);
        top.push_circle(x, y - 0.14 * r, 0.84 * r);
    }
    if let Some(base) = base.finish() {
        fill(pix, &base, shade(ctx.theme, color, 0.3), ctx.alpha, t);
    }
    if let Some(top) = top.finish() {
        fill(pix, &top, mix(color, WHITE, 0.2), ctx.alpha, t);
    }
}

/// Uma peça (caminho `path`) de cor `color`, com a lateral escura aparecendo embaixo.
fn piece(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    path: &tiny_skia::Path,
    color: Rgba,
    t: Transform,
) {
    let side = t.pre_translate(0.0, 2.5 * ctx.scale);
    fill(pix, path, shade(ctx.theme, color, 0.35), ctx.alpha, side);
    fill(pix, path, color, ctx.alpha, t);
}

/// Disco B: placa redonda cinza com espessura e pinos em grade.
fn stud_plate(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let s = ctx.scale;
    let c = ctx.center;
    let r = ctx.plate - 6.0 * s;
    let grey = plate_color(ctx.theme);
    if let Some(disc) = circle(c, r) {
        fill(
            pix,
            &disc,
            shade(ctx.theme, grey, 0.35),
            ctx.alpha,
            t.pre_translate(0.0, 4.0 * s),
        );
        fill(pix, &disc, grey, ctx.alpha, t);
    }
    let pitch = PITCH * s;
    let n = (r / pitch).ceil() as i32;
    let mut centers = Vec::new();
    for row in -n..=n {
        for col in -n..=n {
            let (x, y) = ((col as f32 + 0.5) * pitch, (row as f32 + 0.5) * pitch);
            if x.hypot(y) + STUD * s + 4.0 * s < r {
                centers.push((c.0 + x, c.1 + y));
            }
        }
    }
    studs(pix, ctx, &centers, STUD * s, grey, t);
}

/// Disco C: disco montado com peças 2 × 2 coloridas, de borda em degraus.
fn built_disc(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let c = ctx.center;
    // As peças podem passar um pouco do prato, até a folga do tile: a borda em degraus fica
    // mais cheia.
    let r = ctx.max_radius() - 4.0 * s;
    let tile = 2.0 * PITCH * s;
    let n = (r / tile).ceil() as i32;
    let mut k = 0u32;
    for row in -n..n {
        for col in -n..n {
            let (x0, y0) = (col as f32 * tile, row as f32 * tile);
            let corners = [
                (x0, y0),
                (x0 + tile, y0),
                (x0, y0 + tile),
                (x0 + tile, y0 + tile),
            ];
            // A peça entra inteira, com a lateral de 2,5 px embaixo.
            if corners.iter().any(|(x, y)| x.hypot(y + 3.0 * s) > r) {
                continue;
            }
            k += 1;
            let pts = corners.map(|(x, y)| (c.0 + x, c.1 + y));
            let i = (noise(k, 91) * sw.len() as f32) as usize;
            let color = pick_avoiding(&sw, i, &covering(ctx, &pts));
            let gap = 1.0 * s;
            let rect = rounded_rect(
                c.0 + x0 + gap,
                c.1 + y0 + gap,
                tile - 2.0 * gap,
                tile - 2.0 * gap,
                2.0 * s,
            );
            if let Some(rect) = rect {
                piece(pix, ctx, &rect, color, t);
            }
            let q = tile / 4.0;
            let centers = [(q, q), (3.0 * q, q), (q, 3.0 * q), (3.0 * q, 3.0 * q)]
                .map(|(dx, dy)| (c.0 + x0 + dx, c.1 + y0 + dy));
            studs(pix, ctx, &centers, STUD * s, color, t);
        }
    }
}

/// Disco D: mosaico de ladrilhos lisos 1 × 1, de todas as cores, sobre o rejunte.
fn mosaic(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let p = &ctx.theme.palette;
    let mut colors = swatches(ctx.theme);
    colors.push(p.background);
    colors.push(plate_color(ctx.theme));
    let s = ctx.scale;
    let c = ctx.center;
    let r = ctx.max_radius() - 3.0 * s;
    let cell = 14.0 * s;
    let n = (r / cell).ceil() as i32;
    let mut by_color: Vec<PathBuilder> = colors.iter().map(|_| PathBuilder::new()).collect();
    let mut grout = PathBuilder::new();
    for row in -n..n {
        for col in -n..n {
            let (x0, y0) = (col as f32 * cell, row as f32 * cell);
            let far = [
                (x0, y0),
                (x0 + cell, y0),
                (x0, y0 + cell),
                (x0 + cell, y0 + cell),
            ]
            .iter()
            .map(|(x, y)| x.hypot(*y))
            .fold(0.0, f32::max);
            if far > r {
                continue;
            }
            if let Some(cellr) = Rect::from_xywh(c.0 + x0, c.1 + y0, cell, cell) {
                grout.push_rect(cellr);
            }
            let id = ((row + n) * 2 * n + col + n) as u32;
            let k = (noise(id, 92) * colors.len() as f32) as usize % colors.len();
            let gap = 1.2 * s;
            let tile = Rect::from_xywh(
                c.0 + x0 + gap,
                c.1 + y0 + gap,
                cell - 2.0 * gap,
                cell - 2.0 * gap,
            );
            if let (Some(tile), Some(pb)) = (tile, by_color.get_mut(k)) {
                pb.push_rect(tile);
            }
        }
    }
    if let Some(grout) = grout.finish() {
        fill(
            pix,
            &grout,
            shade(ctx.theme, p.background, 0.25),
            ctx.alpha,
            t,
        );
    }
    for (pb, color) in by_color.into_iter().zip(colors) {
        if let Some(path) = pb.finish() {
            fill(pix, &path, color, ctx.alpha, t);
        }
    }
}

/// Uma peça curva da faixa, de `r0` a `r1` e de `a0` a `a1`, com um vão entre as vizinhas.
fn arc_piece(ctx: &BackdropCtx, r0: f32, r1: f32, a0: f32, a1: f32) -> Option<tiny_skia::Path> {
    let gap = 1.2 * ctx.scale / r1.max(1.0);
    let (c0, c1) = ctx.center;
    wedge(c0, c1, r0, r1, a0 + gap, a1 - gap)
}

/// Pinos espalhados por uma peça curva: `per` pinos no meio de `r0..r1`.
fn arc_studs(ctx: &BackdropCtx, r: f32, a0: f32, a1: f32, per: usize) -> Vec<(f32, f32)> {
    (0..per)
        .map(|k| {
            let u = (k as f32 + 0.5) / per as f32;
            polar(ctx.center, r, a0 + (a1 - a0) * u)
        })
        .collect()
}

/// Anel A: tijolos encaixados em duas fiadas desencontradas, como uma parede vista de cima.
fn brick_courses(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let (ri, ro) = ring_band(ctx);
    let ro = ro - 3.0 * s;
    let mid = (ri + ro) / 2.0;
    let n = 14;
    let step = TAU / n as f32;
    let mut k = 0u32;
    for (course, (r0, r1)) in [(ri, mid), (mid, ro)].into_iter().enumerate() {
        let off = if course == 0 { 0.0 } else { step / 2.0 };
        for j in 0..n {
            k += 1;
            let a0 = -FRAC_PI_2 + off + j as f32 * step;
            let i = (noise(k, 93) * sw.len() as f32) as usize;
            let under = covering(ctx, &arc_points(ctx, r0, r1, a0, a0 + step));
            let color = pick_avoiding(&sw, i, &under);
            if let Some(path) = arc_piece(ctx, r0, r1, a0, a0 + step) {
                piece(pix, ctx, &path, color, t);
            }
            let per = if course == 0 { 2 } else { 3 };
            let centers = arc_studs(ctx, (r0 + r1) / 2.0, a0, a0 + step, per);
            studs(pix, ctx, &centers, 0.8 * STUD * s, color, t);
        }
    }
}

/// Anel B: placas cinza com espessura, em oito trechos, cobertas de pinos em duas fileiras.
fn plate_ring(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let s = ctx.scale;
    let grey = plate_color(ctx.theme);
    let (ri, ro) = ring_band(ctx);
    let ro = ro - 3.0 * s;
    let n = 8;
    let step = TAU / n as f32;
    let rows = [ri + (ro - ri) * 0.3, ri + (ro - ri) * 0.72];
    for j in 0..n {
        let a0 = -FRAC_PI_2 + step / 2.0 + j as f32 * step;
        if let Some(path) = arc_piece(ctx, ri, ro, a0, a0 + step) {
            piece(pix, ctx, &path, grey, t);
        }
        for r in rows {
            let per = ((r * step) / (PITCH * s)).floor().max(1.0) as usize;
            let centers = arc_studs(ctx, r, a0, a0 + step, per);
            studs(pix, ctx, &centers, STUD * s, grey, t);
        }
    }
}

/// Anel C: uma fiada só de peças 1 × 2 deitadas na direção do raio, as cores em ordem.
fn color_pieces(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let (ri, ro) = ring_band(ctx);
    let ro = ro - 3.0 * s;
    let n = 28;
    let step = TAU / n as f32;
    let mut last: Option<Rgba> = None;
    for j in 0..n {
        let a0 = -FRAC_PI_2 + j as f32 * step;
        // Alternando as cores, sem repetir a vizinha nem a da pílula em cima.
        let mut avoid = covering(ctx, &arc_points(ctx, ri, ro, a0, a0 + step));
        avoid.extend(last);
        let color = pick_avoiding(&sw, j, &avoid);
        last = Some(color);
        if let Some(path) = arc_piece(ctx, ri, ro, a0, a0 + step) {
            piece(pix, ctx, &path, color, t);
        }
        let mid = a0 + step / 2.0;
        let centers = [
            polar(ctx.center, ri + (ro - ri) * 0.28, mid),
            polar(ctx.center, ri + (ro - ri) * 0.72, mid),
        ];
        studs(pix, ctx, &centers, 0.85 * STUD * s, color, t);
    }
}

/// Anel D: peças redondas 1 × 1 em três fileiras desencontradas, cada uma com o pino dela.
fn round_pieces(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let (ri, ro) = ring_band(ctx);
    let size = 7.5 * s;
    let rows = [ri + size, (ri + ro) / 2.0, ro - size - 3.0 * s];
    let mut k = 0u32;
    for (row, r) in rows.into_iter().enumerate() {
        let n = (TAU * r / (2.0 * size + 2.0 * s)).floor().max(6.0) as u32;
        for j in 0..n {
            k += 1;
            let ang = (j as f32 + 0.5 * (row % 2) as f32) * TAU / n as f32;
            let c = polar(ctx.center, r, ang);
            let color = pick(&sw, (noise(k, 94) * sw.len() as f32) as usize);
            if let Some(disc) = circle(c, size) {
                piece(pix, ctx, &disc, color, t);
            }
            studs(pix, ctx, &[c], 0.6 * size, color, t);
        }
    }
}

/// Pílulas A: cada pílula vira um tijolo alto, de duas fiadas: a de baixo aparece embaixo
/// dela, mais escura, com a emenda marcada.
fn brick(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let (theme, alpha) = (ctx.theme, ctx.alpha);
    let (center, size) = (pill.center, pill.size);
    let color = pill_color(theme, pill.index);
    // Baixa o bastante para ficar colada na pílula (até ~10 px dela, na escala 1).
    let course = 0.12 * size.1;
    if let Some(path) = item_outline(theme, pill.index, center, size, 0.0) {
        // A fiada de baixo: a lateral escura e, por cima dela, a face na cor da peça.
        let low = t.pre_translate(0.0, course);
        fill(
            pix,
            &path,
            mix(color, theme.palette.text, 0.45),
            alpha,
            low.pre_translate(0.0, 0.2 * course),
        );
        fill(pix, &path, mix(color, theme.palette.text, 0.18), alpha, low);
    }
    // A emenda entre as fiadas, logo abaixo da pílula.
    let (x, y) = (
        center.0 - size.0 / 2.0,
        center.1 + size.1 / 2.0 + 0.45 * course,
    );
    if let Some(seam) = Rect::from_xywh(x + 0.08 * size.0, y, 0.84 * size.0, 1.2 * ctx.scale) {
        fill(
            pix,
            &PathBuilder::from_rect(seam),
            mix(color, theme.palette.text, 0.55),
            alpha,
            t,
        );
    }
}

/// Pílulas B: a pílula ganha o volume de um bloco, as faces de baixo e da direita em 3D, na
/// cor dela escurecida.
fn block_volume(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let d = 10.0 * s;
    let color = pill_color(ctx.theme, pill.index);
    let (hw, hh) = (pill.size.0 / 2.0 - 2.0 * s, pill.size.1 / 2.0 - 2.0 * s);
    let (x0, y0) = (pill.center.0 - hw, pill.center.1 - hh);
    let (x1, y1) = (pill.center.0 + hw, pill.center.1 + hh);
    let right = closed([(x1, y0), (x1 + d, y0 + d), (x1 + d, y1 + d), (x1, y1)]);
    let bottom = closed([(x0, y1), (x1, y1), (x1 + d, y1 + d), (x0 + d, y1 + d)]);
    if let Some(right) = right {
        fill(pix, &right, shade(ctx.theme, color, 0.5), ctx.alpha, t);
    }
    if let Some(bottom) = bottom {
        fill(pix, &bottom, shade(ctx.theme, color, 0.32), ctx.alpha, t);
    }
}

/// Pílulas C: pinos e pecinhas redondas soltos nos vãos, como se tivessem caído da mesa.
fn loose_studs(pix: &mut PixmapMut, ctx: &BackdropCtx, t: Transform) {
    let sw = swatches(ctx.theme);
    let s = ctx.scale;
    let ir = item_radius(ctx);
    let half = item_half(ctx);
    for (i, gap) in gap_angles(ctx) {
        let j = i as u32 * 4;
        let spots = [
            (ir - 4.0 * s, 0.0, 6.0),
            (ir + 16.0 * s, 0.05, 4.5),
            (ir - 24.0 * s, -0.06, 4.5),
            (
                (ir + half + 8.0 * s).min(ctx.max_radius() - 10.0 * s),
                0.12,
                5.0,
            ),
        ];
        for (k, (r, da, size)) in spots.into_iter().enumerate() {
            let id = j + k as u32;
            let c = polar(ctx.center, r, gap + da + (noise(id, 95) - 0.5) * 0.06);
            let color = pick(&sw, (noise(id, 96) * sw.len() as f32) as usize);
            if let Some(disc) = circle(c, size * s) {
                piece(pix, ctx, &disc, color, t);
            }
            studs(pix, ctx, &[c], 0.62 * size * s, color, t);
        }
    }
}

/// Pílulas D: a pílula sobre a própria placa quadrada cinza, com os pinos à mostra em volta
/// dela.
fn own_plate(pix: &mut PixmapMut, ctx: &BackdropCtx, pill: PillBox, t: Transform) {
    let s = ctx.scale;
    let grey = plate_color(ctx.theme);
    let half = pill.size.0.max(pill.size.1) / 2.0 + 12.0 * s;
    let pitch = 2.0 * half / 5.0;
    let (x, y) = (pill.center.0 - half, pill.center.1 - half);
    if let Some(plate) = rounded_rect(x, y, 2.0 * half, 2.0 * half, 3.0 * s) {
        piece(pix, ctx, &plate, grey, t);
    }
    let mut centers = Vec::new();
    for row in 0..5 {
        for col in 0..5 {
            // Só a volta de fora: o miolo fica sob a pílula.
            if (1..4).contains(&row) && (1..4).contains(&col) {
                continue;
            }
            let cx = x + (col as f32 + 0.5) * pitch;
            let cy = y + (row as f32 + 0.5) * pitch;
            centers.push((cx, cy));
        }
    }
    studs(pix, ctx, &centers, 0.3 * pitch, grey, t);
}

#[cfg(test)]
mod tests {
    #[test]
    fn blocos_variants_are_distinct() {
        super::super::family_check::assert_variants_distinct("blocos");
    }
}
