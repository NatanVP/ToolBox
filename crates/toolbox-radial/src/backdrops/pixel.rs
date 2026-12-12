//! Arcade: células inteiras, moedas, alvenaria e trilhas de jogo genéricas.
//!
//! - Disco: A o de hoje · B borda em degraus de pixel com estrelas no miolo · C chão de
//!   tijolos embaixo · D grade de pixels de tela antiga.
//! - Anel: A anel em degraus · B anel de moedas · C anel de tijolos por fora das pílulas ·
//!   D pista tracejada.
//! - Pílulas: A sombra dura de 4 px · B botão de fliperama · C seta de pixel para o centro ·
//!   D trilha de pontos nos vãos.

use std::f32::consts::TAU;

use tiny_skia::{PixmapMut, Transform};
use toolbox_core::theme::{BackdropMode, VariantLetter};

use super::shapes::{Ink, gap_angles, item_half, item_radius, step};
use super::{BackdropCtx, generic, ring_band};

pub(super) fn draw(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    transform: Transform,
) -> bool {
    use BackdropMode::{Anel, Disco, Pilulas};
    use VariantLetter::{A, B, C, D};
    if mode == Disco && letter == A {
        return generic::draw(pix, ctx, mode, transform);
    }
    let s = ctx.scale;
    let cell = 4.0 * s;
    let (cx, cy) = ctx.center;
    let (inner, outer) = ring_band(ctx);
    let r = outer - 10.0 * s;
    let p = &ctx.theme.palette;
    let mut ink = Ink {
        pix,
        ctx,
        transform,
        pixel: true,
    };
    if mode == Disco || (mode == Anel && letter == A) {
        let radius = if mode == Disco { ctx.plate } else { outer };
        let n = (radius / cell).ceil() as i32;
        for y in -n..n {
            for x in -n..n {
                let d = ((x as f32 + 0.5) * cell).hypot((y as f32 + 0.5) * cell);
                if d > radius - cell || (mode == Anel && d < inner + cell) {
                    continue;
                }
                let rim = d > radius - 3.0 * cell || (mode == Anel && d < inner + 3.0 * cell);
                let color = if rim {
                    p.accent
                } else {
                    ctx.theme.backdrop.color
                };
                ink.rect(
                    (cx + x as f32 * cell, cy + y as f32 * cell, cell, cell),
                    color,
                    1.0,
                );
            }
        }
    }
    match (mode, letter) {
        (Disco, B) => {
            // Estrelas fixas no miolo, dentro dos itens: posições em fração do raio livre.
            let hole = (item_radius(ctx) - item_half(ctx) - 3.0 * cell).max(0.0);
            for (k, a) in [
                (0.75, 0.6),
                (0.45, 2.3),
                (0.85, 3.4),
                (0.3, 4.4),
                (0.65, 5.5),
            ] {
                let (x, y) = ink.polar(k * hole, a);
                ink.rect((x - cell, y, 3.0 * cell, cell), p.text, 1.0);
                ink.rect((x, y - cell, cell, 3.0 * cell), p.text, 1.0);
            }
        }
        (Disco, C) => {
            // Três fileiras deslocadas: juntas visíveis, sem sprites de jogos existentes.
            for row in 0..3 {
                let y = cy + ctx.plate - 48.0 * s + row as f32 * 12.0 * s;
                let dy = y - cy;
                let half = (ctx.plate.powi(2) - dy.powi(2)).max(0.0).sqrt() - 10.0 * s;
                for col in -7..8 {
                    let x = cx + col as f32 * 24.0 * s + (row % 2) as f32 * 12.0 * s;
                    if (x - cx).abs() + 22.0 * s > half {
                        continue;
                    }
                    ink.rect((x, y, 22.0 * s, 10.0 * s), p.accent, 1.0);
                    ink.rect((x + 2.0 * s, y + 2.0 * s, 18.0 * s, 2.0 * s), p.text, 1.0);
                }
            }
        }
        (Disco, D) => {
            let n = (ctx.plate / (8.0 * s)) as i32;
            for y in -n..=n {
                for x in -n..=n {
                    if (x as f32).hypot(y as f32) * 8.0 * s < ctx.plate - 16.0 * s {
                        ink.rect(
                            (
                                cx + x as f32 * 8.0 * s,
                                cy + y as f32 * 8.0 * s,
                                2.0 * s,
                                2.0 * s,
                            ),
                            p.accent,
                            1.0,
                        );
                    }
                }
            }
        }
        (Anel, A) => {}
        (Anel, B) => {
            for i in 0..24 {
                let (x, y) = ink.polar(r, TAU * i as f32 / 24.0);
                ink.rect((x - 4.0 * s, y - 7.0 * s, 8.0 * s, 14.0 * s), p.accent, 1.0);
                ink.rect((x - 7.0 * s, y - 4.0 * s, 14.0 * s, 8.0 * s), p.accent, 1.0);
                ink.rect((x - s, y - 4.0 * s, 2.0 * s, 8.0 * s), p.text, 1.0);
            }
        }
        (Anel, C) => {
            // Os tijolos correm por fora das pílulas, onde não ficam escondidos atrás delas.
            let r = (item_radius(ctx) + item_half(ctx) + 7.0 * s).min(outer - 6.0 * s);
            let n = ((TAU * r) / (16.0 * s)).floor().max(8.0) as usize;
            for i in 0..n {
                let (x, y) = ink.polar(r, TAU * i as f32 / n as f32);
                ink.rect(
                    (x - 7.0 * s, y - 5.0 * s, 14.0 * s, 10.0 * s),
                    p.border,
                    1.0,
                );
                ink.rect((x - 5.0 * s, y - 3.0 * s, 10.0 * s, 3.0 * s), p.accent, 1.0);
            }
        }
        (Anel, D) => {
            for lane in [-5.0, 5.0] {
                for i in 0..64 {
                    if i % 4 == 3 {
                        continue;
                    }
                    let (x, y) = ink.polar(r + lane * s, TAU * i as f32 / 64.0);
                    ink.rect((x - s, y - s, 2.0 * s, 2.0 * s), p.accent, 1.0);
                }
            }
        }
        (Pilulas, A) => {
            for item in ctx.items {
                ink.rect(
                    (
                        item.center.0 - item.size.0 / 2.0 + 4.0 * s,
                        item.center.1 - item.size.1 / 2.0 + 4.0 * s,
                        item.size.0,
                        item.size.1,
                    ),
                    p.border,
                    1.0,
                );
            }
        }
        (Pilulas, B) => {
            for item in ctx.items {
                let (x, y) = (
                    item.center.0 - item.size.0 / 2.0 - 4.0 * s,
                    item.center.1 - item.size.1 / 2.0 - 4.0 * s,
                );
                ink.rect(
                    (x, y, item.size.0 + 8.0 * s, item.size.1 + 12.0 * s),
                    p.border,
                    1.0,
                );
                ink.rect(
                    (x + 2.0 * s, y + 2.0 * s, item.size.0 + 4.0 * s, 4.0 * s),
                    p.text,
                    1.0,
                );
                ink.rect(
                    (
                        x + 2.0 * s,
                        y + item.size.1 + 6.0 * s,
                        item.size.0 + 4.0 * s,
                        4.0 * s,
                    ),
                    p.accent,
                    1.0,
                );
            }
        }
        (Pilulas, C) => {
            // Seta de pixel para o centro, no eixo dominante da direção: sai sempre uma
            // ponta limpa (`<`, `>`, `^`, `v`) com o cabo, e não um canto em "L".
            for item in ctx.items {
                let radius =
                    (item.center.0 - cx).hypot(item.center.1 - cy) - item.size.1 / 2.0 - 16.0 * s;
                let (dx, dy) = (-item.angle.cos(), -item.angle.sin());
                // Para onde a seta aponta (o centro) e o eixo de lado, em células inteiras.
                let (fx, fy) = if dx.abs() >= dy.abs() {
                    (dx.signum(), 0.0)
                } else {
                    (0.0, dy.signum())
                };
                let (sx, sy) = (-fy, fx);
                let tip = ink.polar(radius, item.angle);
                let at = |along: f32, side: f32| {
                    (
                        tip.0 - fx * along * cell + sx * side * cell - cell / 2.0,
                        tip.1 - fy * along * cell + sy * side * cell - cell / 2.0,
                    )
                };
                let mut cells = vec![(0.0, 0.0)];
                for k in 1..3 {
                    let k = k as f32;
                    cells.extend([(k, k), (k, -k)]);
                }
                cells.extend([(1.0, 0.0), (2.0, 0.0), (3.0, 0.0)]);
                for (along, side) in cells {
                    let (x, y) = at(along, side);
                    ink.rect((x, y, cell, cell), p.accent, 1.0);
                }
            }
        }
        (Pilulas, D) => {
            // Quatro pontos em cada vão, seja qual for o número de itens.
            let d = step(ctx) / 10.0;
            for (_, gap) in gap_angles(ctx) {
                for j in [-1.5f32, -0.5, 0.5, 1.5] {
                    let (x, y) = ink.polar(r, gap + j * d);
                    ink.rect((x - 2.0 * s, y - 2.0 * s, 4.0 * s, 4.0 * s), p.accent, 1.0);
                }
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Pixmap;
    #[test]
    fn pixel_backdrops_snap_to_whole_cells() {
        let mut theme = crate::builtin_catalog().resolve("pixel").expect("tema");
        // Cores opacas isolam cobertura geométrica de transparência deliberada da paleta.
        theme.palette.accent.a = 255;
        theme.palette.border.a = 255;
        theme.palette.text.a = 255;
        theme.backdrop.color.a = 255;
        let items = [super::super::ItemGeom {
            center: (393.25, 153.75),
            angle: -std::f32::consts::FRAC_PI_2,
            size: (90.5, 48.5),
        }];
        let ctx = BackdropCtx {
            center: (392.25, 392.75),
            inner: 200.0,
            outer: 290.0,
            plate: 330.0,
            scale: 2.0,
            tile: 784.0,
            theme: &theme,
            items: &items,
            panel: false,
            alpha: 1.0,
            face: None,
        };
        for mode in [
            BackdropMode::Disco,
            BackdropMode::Anel,
            BackdropMode::Pilulas,
        ] {
            for letter in VariantLetter::ALL {
                if mode == BackdropMode::Disco && letter == VariantLetter::A {
                    continue;
                }
                let mut p = Pixmap::new(784, 784).expect("tile");
                draw(&mut p.as_mut(), &ctx, mode, letter, Transform::identity());
                assert!(p.pixels().iter().any(|c| c.alpha() > 0));
                assert!(
                    p.pixels().iter().all(|c| matches!(c.alpha(), 0 | 255)),
                    "{mode:?} {letter}: cobertura parcial"
                );
            }
        }
    }
}
