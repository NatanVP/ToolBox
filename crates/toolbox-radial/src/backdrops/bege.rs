//! Bege: desktop antigo com biséis, janelas, disquetes e cursor de seleção.
//!
//! - Disco: A o de hoje · B janela retrô com barra de título · C bisel em relevo com o miolo
//!   afundado · D pontilhado (dither).
//! - Anel: A moldura com bisel em relevo · B janelinhas nos vãos · C anel pontilhado ·
//!   D disquetes nos vãos.
//! - Pílulas: A botões com bisel · B cada pílula como uma janela minúscula · C sombra
//!   pontilhada · D cursor de seta em pixel na pílula em foco ([`draw_focus`]).
//!
//! O tema Bege usa painel: o prato é quadrado. Num tema do usuário da família com disco, os
//! mesmos desenhos saem redondos (`ctx.panel`).

use std::f32::consts::PI;

use tiny_skia::{PathBuilder, PixmapMut, Rect, Transform};
use toolbox_core::theme::{BackdropMode, Rgba, VariantLetter};

use super::shapes::{
    Ink, Line, arc_line, circle_slab, fill_even_odd, gap_angles, label_box, lighten, mix, stroke,
};
use super::{BackdropCtx, PillBox, generic, ring_band};
use crate::skin::fill;

/// Uma caixa `(x, y, largura, altura)` em px físicos.
type Box4 = (f32, f32, f32, f32);

/// O lado iluminado do bisel: a superfície quase branca.
fn light(ctx: &BackdropCtx) -> Rgba {
    lighten(ctx.theme.palette.surface, 0.75)
}

/// O lado na sombra do bisel: a borda puxada para o texto.
fn dark(ctx: &BackdropCtx) -> Rgba {
    mix(ctx.theme.palette.border, ctx.theme.palette.text, 0.35)
}

/// Caixa em relevo: superfície, claro em cima e à esquerda, escuro embaixo e à direita.
fn bevel(ink: &mut Ink, b: Box4) {
    let (x, y, w, h) = b;
    let s = ink.ctx.scale;
    let (lt, dk) = (light(ink.ctx), dark(ink.ctx));
    ink.rect(b, ink.ctx.theme.palette.surface, 1.0);
    ink.rect((x, y, w, 2.0 * s), lt, 1.0);
    ink.rect((x, y, 2.0 * s, h), lt, 1.0);
    ink.rect((x, y + h - 2.0 * s, w, 2.0 * s), dk, 1.0);
    ink.rect((x + w - 2.0 * s, y, 2.0 * s, h), dk, 1.0);
}

/// Janela: caixa em relevo com a barra de título no destaque e o botão de fechar.
fn window(ink: &mut Ink, b: Box4) {
    bevel(ink, b);
    let (x, y, w, _) = b;
    let s = ink.ctx.scale;
    let p = &ink.ctx.theme.palette;
    ink.rect(
        (x + 3.0 * s, y + 3.0 * s, w - 6.0 * s, 9.0 * s),
        p.accent,
        1.0,
    );
    ink.rect(
        (x + w - 10.0 * s, y + 5.0 * s, 5.0 * s, 5.0 * s),
        p.surface,
        1.0,
    );
}

/// O bisel na borda da forma do prato de raio `r` (quadrado no painel, círculo no disco),
/// com 2 px de espessura para dentro (`inward`) ou para fora. `raised`: claro em cima e à
/// esquerda (relevo); senão, escuro em cima e à esquerda (afundado).
fn plate_edge(ink: &mut Ink, r: f32, inward: bool, raised: bool) {
    let ctx = ink.ctx;
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let (top_left, bottom_right) = if raised {
        (light(ctx), dark(ctx))
    } else {
        (dark(ctx), light(ctx))
    };
    if ctx.panel {
        // Retângulos de 2 px pela borda de dentro (ou de fora) do quadrado.
        let t = 2.0 * s;
        let o = if inward { r } else { r + t };
        let side = 2.0 * o;
        ink.rect((cx - o, cy - o, side, t), top_left, 1.0);
        ink.rect((cx - o, cy - o, t, side), top_left, 1.0);
        ink.rect((cx - o, cy + o - t, side, t), bottom_right, 1.0);
        ink.rect((cx + o - t, cy - o, t, side), bottom_right, 1.0);
    } else {
        let r = if inward { r - s } else { r + s };
        // A metade de cima e da esquerda (de 135° a 315°, na tela) e a outra.
        for (a0, color) in [(0.75 * PI, top_left), (-0.25 * PI, bottom_right)] {
            if let Some(p) = arc_line(ctx.center, r, a0, a0 + PI) {
                stroke(
                    ink.pix,
                    &p,
                    color,
                    ctx.alpha,
                    2.0 * s,
                    Line::SHARP,
                    ink.transform,
                );
            }
        }
    }
}

/// O contorno de raio `r` na forma do Bege: quadrado de cantos retos no painel (a janela
/// antiga, com o bisel fechando nos cantos), círculo no disco.
fn outline(pb: &mut PathBuilder, ctx: &BackdropCtx, r: f32) {
    let (cx, cy) = ctx.center;
    if ctx.panel {
        if let Some(rect) = Rect::from_xywh(cx - r, cy - r, 2.0 * r, 2.0 * r) {
            pb.push_rect(rect);
        }
    } else {
        pb.push_circle(cx, cy, r);
    }
}

/// O prato de raio `r` cheio de `color`.
fn plate_fill(ink: &mut Ink, r: f32, color: Rgba) {
    let mut pb = PathBuilder::new();
    outline(&mut pb, ink.ctx, r);
    if let Some(p) = pb.finish() {
        fill(ink.pix, &p, color, ink.ctx.alpha, ink.transform);
    }
}

/// A faixa de `inner` a `outer` cheia de `color` (a moldura, no painel).
fn band_fill(ink: &mut Ink, inner: f32, outer: f32, color: Rgba) {
    let mut pb = PathBuilder::new();
    outline(&mut pb, ink.ctx, outer);
    outline(&mut pb, ink.ctx, inner);
    if let Some(p) = pb.finish() {
        fill_even_odd(ink.pix, &p, color, ink.ctx.alpha, ink.transform);
    }
}

/// A caixa `b` encosta no rótulo ou na pílula de algum item (com 2 px de folga).
fn hits_item(ctx: &BackdropCtx, b: Box4) -> bool {
    let (x, y, w, h) = b;
    let pad = 2.0 * ctx.scale;
    let hit = |(x0, y0, x1, y1): (f32, f32, f32, f32)| {
        x < x1 + pad && x + w > x0 - pad && y < y1 + pad && y + h > y0 - pad
    };
    ctx.items.iter().any(|item| {
        let (ix, iy) = item.center;
        let (hw, hh) = (item.size.0 / 2.0, item.size.1 / 2.0);
        hit((ix - hw, iy - hh, ix + hw, iy + hh)) || label_box(ctx, item).is_some_and(hit)
    })
}

/// Onde vai o enfeite de meio lado `half` no vão de ângulo `a`: dentro da faixa, o mais perto
/// do meio dela, sem encostar em pílula nem em rótulo. `None` se o vão não tem lugar.
fn gap_spot(ctx: &BackdropCtx, a: f32, (hw, hh): (f32, f32)) -> Option<(f32, f32)> {
    let (inner, outer) = ring_band(ctx);
    let mid = (inner + outer) / 2.0;
    let step = 2.0 * ctx.scale;
    let n = ((outer - inner) / step).ceil().max(0.0) as usize;
    let mut radii: Vec<f32> = (0..=n).map(|k| inner + k as f32 * step).collect();
    radii.sort_by(|p, q| (p - mid).abs().total_cmp(&(q - mid).abs()));
    radii.into_iter().find_map(|r| {
        let (x, y) = frame_point(ctx, r, a);
        (!hits_item(ctx, (x - hw, y - hh, 2.0 * hw, 2.0 * hh))).then_some((x, y))
    })
}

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
    let p = &ctx.theme.palette;
    let (inner, outer) = ring_band(ctx);
    let mut ink = Ink {
        pix,
        ctx,
        transform,
        pixel: true,
    };
    match (mode, letter) {
        (Disco, B) => window_plate(&mut ink),
        (Disco, C) => {
            let plate = ctx.plate;
            plate_fill(&mut ink, plate, p.surface);
            plate_edge(&mut ink, plate, true, true);
            let r = plate - 6.0 * s;
            plate_fill(&mut ink, r, ctx.theme.backdrop.color);
            plate_edge(&mut ink, r, true, false);
        }
        (Disco, D) => {
            // O prato na forma do Bege (cantos retos, como B e C), com o pontilhado dentro.
            plate_fill(&mut ink, ctx.plate, ctx.theme.backdrop.color);
            plate_edge(&mut ink, ctx.plate, true, true);
            dither(&mut ink, ctx.plate, None);
        }
        (Anel, A) => {
            // A faixa cheia primeiro e o bisel por cima: a borda de fora em relevo e a do
            // furo afundada, como uma moldura. Sem frestas entre os lados.
            band_fill(&mut ink, inner, outer, p.surface);
            plate_edge(&mut ink, outer, true, true);
            plate_edge(&mut ink, inner, false, false);
        }
        (Anel, B) => {
            // Uma janelinha em cada vão que tem lugar, fora das pílulas e dos rótulos.
            for (_, a) in gap_angles(ctx) {
                if let Some((x, y)) = gap_spot(ctx, a, (13.0 * s, 11.0 * s)) {
                    window(&mut ink, (x - 13.0 * s, y - 11.0 * s, 26.0 * s, 22.0 * s));
                }
            }
        }
        (Anel, C) => dither(&mut ink, outer, Some(inner)),
        (Anel, D) => {
            // Um disquete em cada vão, fora dos rótulos: corpo, etiqueta, metal e trava.
            for (_, a) in gap_angles(ctx) {
                let Some((x, y)) = gap_spot(ctx, a, (10.0 * s, 11.0 * s)) else {
                    continue;
                };
                ink.rect(
                    (x - 10.0 * s, y - 11.0 * s, 20.0 * s, 22.0 * s),
                    dark(ctx),
                    1.0,
                );
                ink.rect(
                    (x - 6.0 * s, y - 10.0 * s, 12.0 * s, 7.0 * s),
                    p.surface,
                    1.0,
                );
                ink.rect((x + 2.0 * s, y - 9.0 * s, 3.0 * s, 5.0 * s), p.accent, 1.0);
                ink.rect((x - 6.0 * s, y + 2.0 * s, 12.0 * s, 8.0 * s), p.text, 0.7);
            }
        }
        (Pilulas, A) | (Pilulas, B) => {
            for item in ctx.items {
                let b = (
                    item.center.0 - item.size.0 / 2.0 - 3.0 * s,
                    item.center.1 - item.size.1 / 2.0 - 3.0 * s,
                    item.size.0 + 6.0 * s,
                    item.size.1 + 6.0 * s,
                );
                if letter == A {
                    bevel(&mut ink, b);
                } else {
                    window(&mut ink, (b.0, b.1 - 10.0 * s, b.2, b.3 + 10.0 * s));
                }
            }
        }
        (Pilulas, C) => {
            // Sombra pontilhada deslocada 4 px para baixo e para a direita: aparece numa tira
            // em L junto da pílula, sem virar uma faixa sob o rótulo.
            let d = 4.0 * s;
            for item in ctx.items {
                let (w, h) = item.size;
                let (x0, y0) = (item.center.0 - w / 2.0, item.center.1 - h / 2.0);
                let cols = (w / (2.0 * s)) as i32;
                let rows = (h / (2.0 * s)) as i32;
                for j in 0..rows {
                    for i in 0..cols {
                        let x = x0 + d + i as f32 * 2.0 * s;
                        let y = y0 + d + j as f32 * 2.0 * s;
                        let under = x < x0 + w && y < y0 + h;
                        if (i + j) % 2 == 0 && !under {
                            ink.rect((x, y, s, s), p.border, 0.9);
                        }
                    }
                }
            }
        }
        (Pilulas, D) => {
            // Cantos de registro, como numa seleção; o cursor fica em `draw_focus`.
            let (len, t) = (6.0 * s, 2.0 * s);
            for item in ctx.items {
                let (w, h) = item.size;
                let x0 = item.center.0 - w / 2.0 - 3.0 * s;
                let y0 = item.center.1 - h / 2.0 - 3.0 * s;
                let (x1, y1) = (x0 + w + 6.0 * s, y0 + h + 6.0 * s);
                for (x, y, right, down) in [
                    (x0, y0, true, true),
                    (x1, y0, false, true),
                    (x0, y1, true, false),
                    (x1, y1, false, false),
                ] {
                    let hx = if right { x } else { x - len };
                    let hy = if down { y } else { y - t };
                    let vx = if right { x } else { x - t };
                    let vy = if down { y } else { y - len };
                    ink.rect((hx, hy, len, t), dark(ctx), 1.0);
                    ink.rect((vx, vy, t, len), dark(ctx), 1.0);
                }
            }
        }
        _ => return false,
    }
    true
}

/// O desenho substitui o prato legado do tema (que seria opaco por cima dele) em todas as
/// versões, menos no Disco A, o visual de hoje.
pub(super) fn replaces_plate(mode: BackdropMode, letter: VariantLetter) -> bool {
    !(mode == BackdropMode::Disco && letter == VariantLetter::A)
}

/// Disco B: o prato vira uma janela, com a barra de título e o nome nela. No painel, a barra
/// corre no alto do quadrado; no disco, é uma fatia horizontal perto do topo.
fn window_plate(ink: &mut Ink) {
    let ctx = ink.ctx;
    let s = ctx.scale;
    let (cx, cy) = ctx.center;
    let p = &ctx.theme.palette;
    let plate = ctx.plate;
    plate_fill(ink, plate, p.surface);
    plate_edge(ink, plate, true, true);
    let size = 8.0 * s;
    let title = "TOOLBOX";
    let (bar_top, text_x) = if ctx.panel {
        let (x, y) = (cx - plate + 3.0 * s, cy - plate + 3.0 * s);
        ink.rect((x, y, 2.0 * plate - 6.0 * s, 12.0 * s), p.accent, 1.0);
        ink.rect(
            (cx + plate - 13.0 * s, y + 3.0 * s, 6.0 * s, 6.0 * s),
            p.surface,
            1.0,
        );
        (y, x + 5.0 * s)
    } else {
        let (y0, y1) = (-0.92 * plate, -0.92 * plate + 12.0 * s);
        if let Some(bar) = circle_slab(ctx.center, plate - 3.0 * s, y0, y1) {
            fill(ink.pix, &bar, p.accent, ctx.alpha, ink.transform);
        }
        (cy + y0, cx - ink.text_width(title, size) / 2.0)
    };
    // O nome na cor do texto sobre o destaque: a barra não o engole.
    ink.text(title, (text_x, bar_top + 9.0 * s), size, p.accent_text, 1.0);
}

/// Pontilhado de 1 px a cada 4 px, dentro do raio `outer` e fora de `inner`, na forma do
/// prato (quadrado no painel, círculo no disco).
fn dither(ink: &mut Ink, outer: f32, inner: Option<f32>) {
    let s = ink.ctx.scale;
    let (cx, cy) = ink.ctx.center;
    let panel = ink.ctx.panel;
    let cell = 4.0 * s;
    let n = (outer / cell) as i32;
    for y in -n..n {
        for x in -n..n {
            let (dx, dy) = ((x as f32 + 0.5) * cell, (y as f32 + 0.5) * cell);
            let d = if panel {
                dx.abs().max(dy.abs())
            } else {
                dx.hypot(dy)
            };
            if (x + y) % 2 == 0 && d < outer - 2.0 * s && inner.is_none_or(|i| d > i + 2.0 * s) {
                ink.rect(
                    (cx + x as f32 * cell, cy + y as f32 * cell, s, s),
                    ink.ctx.theme.palette.border,
                    0.55,
                );
            }
        }
    }
}

/// O cursor de seta em pixel na pílula em foco (Pílulas D), em células de 2 px. A ponta fica
/// no canto de cima e à direita da pílula (crescida e subida, como o menu a desenha), por
/// fora dela; o corpo desce ao lado, longe do rótulo de baixo.
pub(super) fn draw_focus(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    focused: Option<PillBox>,
    transform: Transform,
) {
    let Some(pill) = focused.filter(|p| p.index < ctx.items.len()) else {
        return;
    };
    let s = ctx.scale;
    let cell = 2.0 * s;
    let (x, y) = (
        pill.center.0 + pill.size.0 / 2.0 + s,
        pill.center.1 - pill.size.1 / 2.0 + 2.0 * s,
    );
    let mut ink = Ink {
        pix,
        ctx,
        transform,
        pixel: true,
    };
    // Silhueta de seta genérica: contorno escuro e preenchimento claro.
    for row in 0..12 {
        let width = if row < 9 { row / 2 + 1 } else { 2 };
        let yy = y + row as f32 * cell;
        ink.rect(
            (x, yy, width as f32 * cell, cell),
            ctx.theme.palette.text,
            1.0,
        );
        if row > 1 && row < 8 && width > 2 {
            ink.rect(
                (x + cell, yy, (width - 2) as f32 * cell, cell),
                light(ctx),
                1.0,
            );
        }
    }
}

/// Distribui os ornamentos na moldura quadrada dos temas com painel.
fn frame_point(ctx: &BackdropCtx, radius: f32, angle: f32) -> (f32, f32) {
    let (sin, cos) = angle.sin_cos();
    let radius = if ctx.panel {
        radius / cos.abs().max(sin.abs())
    } else {
        radius
    };
    (ctx.center.0 + radius * cos, ctx.center.1 + radius * sin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Pixmap;

    fn ctx_with<'a>(
        theme: &'a toolbox_core::theme::Theme,
        items: &'a [super::super::ItemGeom],
    ) -> BackdropCtx<'a> {
        BackdropCtx {
            center: (196.0, 196.0),
            inner: 90.0,
            outer: 150.0,
            plate: 180.0,
            scale: 1.0,
            tile: 392.0,
            theme,
            items,
            panel: true,
            alpha: 1.0,
            face: None,
        }
    }

    #[test]
    fn cursor_follows_focus_and_ignores_missing_items() {
        let theme = crate::builtin_catalog().resolve("bege").expect("tema");
        let items = [
            super::super::ItemGeom {
                center: (196.0, 76.0),
                angle: 0.0,
                size: (48.0, 48.0),
            },
            super::super::ItemGeom {
                center: (316.0, 196.0),
                angle: 1.0,
                size: (48.0, 48.0),
            },
        ];
        let ctx = ctx_with(&theme, &items);
        let mut a = Pixmap::new(392, 392).expect("tile");
        let mut b = a.clone();
        let missing = PillBox {
            index: 2,
            ..PillBox::at_rest(1, &items[1])
        };
        for focus in [None, Some(missing)] {
            draw_focus(&mut a.as_mut(), &ctx, focus, Transform::identity());
            assert_eq!(a.data(), b.data());
        }
        let first = PillBox::at_rest(0, &items[0]);
        let second = PillBox::at_rest(1, &items[1]);
        draw_focus(&mut a.as_mut(), &ctx, Some(first), Transform::identity());
        draw_focus(&mut b.as_mut(), &ctx, Some(second), Transform::identity());
        assert_ne!(a.data(), b.data());
        assert!(super::super::follows_focus(
            "bege",
            BackdropMode::Pilulas,
            VariantLetter::D
        ));
        assert!(!super::super::follows_focus(
            "bege",
            BackdropMode::Disco,
            VariantLetter::D
        ));
    }

    #[test]
    fn cursor_is_visible_and_outside_the_grown_pill() {
        // O cursor vai por fora da pílula em foco, crescida: nada dele dentro dela, e grande
        // o bastante para se ver (células de 2 px).
        let theme = crate::builtin_catalog().resolve("bege").expect("tema");
        let items = [super::super::ItemGeom {
            center: (196.0, 76.0),
            angle: -std::f32::consts::FRAC_PI_2,
            size: (48.0, 48.0),
        }];
        let ctx = ctx_with(&theme, &items);
        let grown = PillBox {
            index: 0,
            center: (196.0, 73.0),
            size: (56.0, 56.0),
        };
        let mut p = Pixmap::new(392, 392).expect("tile");
        draw_focus(&mut p.as_mut(), &ctx, Some(grown), Transform::identity());
        let drawn: Vec<(u32, u32)> = (0..392u32)
            .flat_map(|y| (0..392u32).map(move |x| (x, y)))
            .filter(|&(x, y)| p.pixel(x, y).is_some_and(|c| c.alpha() > 0))
            .collect();
        assert!(drawn.len() > 120, "cursor pequeno: {} px", drawn.len());
        let (x0, y0, x1, y1) = (168.0, 45.0, 224.0, 101.0);
        let inside = drawn.iter().any(|&(x, y)| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            x > x0 && x < x1 && y > y0 && y < y1
        });
        assert!(!inside, "cursor dentro da pílula");
    }

    #[test]
    fn title_shows_on_its_bar() {
        // O nome da janela (Disco B) aparece na barra de título: lá há pixels na cor do texto
        // sobre o destaque, e não só o destaque.
        use super::super::family_check::{backdrop, skin};
        let s = skin("bege", BackdropMode::Disco, VariantLetter::B);
        let p = backdrop(&s);
        let want = s.theme().palette.accent_text;
        let close = |c: tiny_skia::ColorU8| {
            let d = |a: u8, b: u8| u32::from(a.abs_diff(b));
            d(c.red(), want.r) + d(c.green(), want.g) + d(c.blue(), want.b) < 60
        };
        // A barra fica nos 20 px de cima do prato, que encosta no alto do tile.
        let text = (0..p.height().min(40))
            .flat_map(|y| (0..p.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                p.pixel(x, y)
                    .is_some_and(|c| c.alpha() > 0 && close(c.demultiply()))
            })
            .count();
        assert!(text > 20, "título invisível: {text} px");
    }
}
