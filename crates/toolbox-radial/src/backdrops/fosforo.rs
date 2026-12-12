//! Fósforo: tubo CRT, terminal ASCII e instrumentos de osciloscópio.
//!
//! - Disco: A o de hoje (scanlines) · B moldura de tubo CRT com vinheta · C caracteres ASCII
//!   apagados no miolo · D grade de osciloscópio com a onda no miolo.
//! - Anel: A anel de scanlines (genérico) · B anel de caracteres `=-=-` · C onda senoidal
//!   fechada na borda de fora · D colchetes em cada item, ligados por uma linha.
//! - Pílulas: A brilho verde de fósforo · B réguas ASCII `+----+` · C prompt `>` antes de cada
//!   rótulo · D ligações pontilhadas do centro.
//!
//! Os enfeites que cruzariam um rótulo param antes dele ([`runs_outside_labels`]).

use std::f32::consts::{FRAC_PI_2, TAU};

use tiny_skia::{PixmapMut, Transform};
use toolbox_core::theme::{BackdropMode, VariantLetter};

use super::shapes::{Ink, dense, in_label, item_half, item_radius, runs_outside_labels};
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
    if letter == A && mode != Pilulas {
        return generic::draw(pix, ctx, mode, transform);
    }
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let (inner, outer) = ring_band(ctx);
    let accent = ctx.theme.palette.accent;
    if mode == Disco {
        generic::draw(pix, ctx, mode, transform);
    }
    let mut ink = Ink {
        pix,
        ctx,
        transform,
        pixel: false,
    };
    // O miolo livre: dentro dos itens e dos rótulos.
    let hole = (item_radius(ctx) - item_half(ctx) - 10.0 * s).max(0.0);
    match (mode, letter) {
        (Disco, B) => {
            // Vidro curvo: contornos encaixados e vinheta escura na periferia do tubo.
            for i in 0..9 {
                ink.circle(
                    ctx.center,
                    ctx.plate - (i as f32 + 1.0) * s,
                    2.0 * s,
                    ctx.theme.palette.border,
                    0.16,
                );
            }
            ink.circle(
                (cx, cy - 3.0 * s),
                ctx.plate - 14.0 * s,
                1.5 * s,
                accent,
                0.8,
            );
            // O reflexo do vidro: um traço na corda do alto, a 12% do raio da borda.
            let r = ctx.plate - 14.0 * s;
            let depth = 0.12 * r;
            let chord = (r * r - (r - depth).powi(2)).max(0.0).sqrt();
            let y = cy - r + depth;
            ink.line(
                &[(cx - 0.6 * chord, y), (cx + 0.35 * chord, y)],
                2.0 * s,
                accent,
                0.5,
            );
        }
        (Disco, C) => {
            // Linhas de terminal apagadas, só no miolo, cortadas na largura de cada fileira.
            let size = 10.0 * s;
            let rows = (hole / (14.0 * s)).floor() as i32;
            for row in -rows..=rows {
                let y = cy + row as f32 * 14.0 * s;
                let half = (hole * hole - (y - cy).powi(2)).max(0.0).sqrt();
                let line = if row % 2 == 0 {
                    "0101 :: READY :: 0101 "
                } else {
                    "$ SYS / DEV / NULL "
                };
                let mut text = String::new();
                for c in line.chars().cycle().take(64) {
                    text.push(c);
                    if ink.text_width(&text, size) > 2.0 * half {
                        text.pop();
                        break;
                    }
                }
                let w = ink.text_width(&text, size);
                ink.text(
                    text.trim_end(),
                    (cx - w / 2.0, y + 0.35 * size),
                    size,
                    accent,
                    0.23,
                );
            }
        }
        (Disco, D) => {
            // A grade cobre o disco e para nos rótulos; a onda corre no miolo.
            let r = ctx.plate - 15.0 * s;
            for i in -6i32..=6 {
                let d = i as f32 * 20.0 * s;
                let h = (r * r - d * d).max(0.0).sqrt();
                for (a, b) in [
                    ((cx - h, cy + d), (cx + h, cy + d)),
                    ((cx + d, cy - h), (cx + d, cy + h)),
                ] {
                    for run in runs_outside_labels(ctx, &dense(a, b, 2.0 * s), 3.0 * s) {
                        ink.line(&run, s, accent, 0.25);
                    }
                }
            }
            let amp = (0.3 * hole).min(22.0 * s);
            let points: Vec<_> = (0..120)
                .map(|i| {
                    let x = -hole + 2.0 * hole * i as f32 / 119.0;
                    (cx + x, cy + (x / (0.18 * hole).max(s)).sin() * amp)
                })
                .filter(|&(x, y)| (x - cx).hypot(y - cy) < hole)
                .collect();
            ink.line(&points, 2.0 * s, accent, 0.65);
        }
        (Anel, B) => {
            let r = outer - 5.0 * s;
            for i in 0..48 {
                let p = ink.polar(r, TAU * i as f32 / 48.0);
                if !in_label(ctx, p, 4.0 * s) {
                    let c = if i % 2 == 0 { "=" } else { "-" };
                    ink.text(c, p, 10.0 * s, accent, 0.75);
                }
            }
        }
        (Anel, C) => {
            // A onda corre na borda de fora da faixa, além dos itens, e para nos rótulos.
            let amp = 3.0 * s;
            let r = outer - amp - 2.0 * s;
            let points: Vec<_> = (0..=720)
                .map(|i| {
                    let a = TAU * i as f32 / 720.0;
                    ink.polar(r + amp * (a * 24.0).sin(), a)
                })
                .collect();
            for run in runs_outside_labels(ctx, &points, 3.0 * s) {
                ink.line(&run, 2.0 * s, accent, 0.8);
            }
            ink.circle(ctx.center, inner + 2.0 * s, 0.6 * s, accent, 0.2);
        }
        (Anel, D) => {
            // Um colchete por item, de cada lado da faixa (por dentro e por fora), e a linha
            // que liga os de fora.
            let half = (item_half(ctx) + 6.0 * s) / outer.max(1.0);
            let tick = 5.0 * s;
            for item in ctx.items {
                let a = item.angle;
                for (r, dir) in [(outer - 2.0 * s, -1.0), (inner + 2.0 * s, 1.0)] {
                    let p0 = ink.polar(r + dir * tick, a - half);
                    let p1 = ink.polar(r, a - half);
                    let arc: Vec<_> = (0..=12)
                        .map(|k| ink.polar(r, a - half + 2.0 * half * k as f32 / 12.0))
                        .collect();
                    let p2 = ink.polar(r + dir * tick, a + half);
                    let mut bracket = vec![p0, p1];
                    bracket.extend(arc);
                    bracket.push(p2);
                    for run in runs_outside_labels(ctx, &bracket, 2.0 * s) {
                        ink.line(&run, 1.5 * s, accent, 0.9);
                    }
                }
            }
            let r = outer - 2.0 * s;
            let ring: Vec<_> = (0..=360)
                .map(|k| ink.polar(r, TAU * k as f32 / 360.0 - FRAC_PI_2))
                .collect();
            for run in runs_outside_labels(ctx, &ring, 3.0 * s) {
                ink.line(&run, s, accent, 0.45);
            }
        }
        (Pilulas, A) => {
            for item in ctx.items {
                for k in (1..=4).rev() {
                    let e = k as f32 * 2.0 * s;
                    ink.rect(
                        (
                            item.center.0 - item.size.0 / 2.0 - e,
                            item.center.1 - item.size.1 / 2.0 - e,
                            item.size.0 + 2.0 * e,
                            item.size.1 + 2.0 * e,
                        ),
                        accent,
                        0.045,
                    );
                }
            }
        }
        (Pilulas, B) => {
            // Réguas `+----+` em cima e embaixo, medidas na largura do item com folga. Sem as
            // laterais `|`: o rótulo, mais largo que o item, passaria por elas.
            let size = 10.0 * s;
            for item in ctx.items {
                let want = item.size.0 + 24.0 * s;
                let dash = ink.text_width("-", size).max(s);
                let n = ((want - 2.0 * ink.text_width("+", size)) / dash)
                    .floor()
                    .max(1.0) as usize;
                let rule = format!("+{}+", "-".repeat(n));
                let w = ink.text_width(&rule, size);
                let x = item.center.0 - w / 2.0;
                let (top, bottom) = (
                    item.center.1 - item.size.1 / 2.0 - 2.0 * s,
                    item.center.1 + item.size.1 / 2.0 + 9.0 * s,
                );
                ink.text(&rule, (x, top), size, accent, 0.8);
                ink.text(&rule, (x, bottom), size, accent, 0.8);
            }
        }
        (Pilulas, C) => {
            for item in ctx.items {
                ink.text(
                    ">",
                    (
                        item.center.0 - item.size.0 / 2.0 - 12.0 * s,
                        item.center.1 + 5.0 * s,
                    ),
                    14.0 * s,
                    accent,
                    0.9,
                );
            }
        }
        (Pilulas, D) => {
            for item in ctx.items {
                let end = (item.center.0 - cx).hypot(item.center.1 - cy) - item.size.1;
                let mut r = 24.0 * s;
                while r < end {
                    let p = ink.polar(r, item.angle);
                    if !in_label(ctx, p, 2.0 * s) {
                        ink.circle(p, s, 0.0, accent, 0.6);
                    }
                    r += 7.0 * s;
                }
            }
        }
        _ => return false,
    }
    true
}
