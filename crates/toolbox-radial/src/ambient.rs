//! Loops com o menu aberto e estilos de barras da pílula de gravação (Fase 5).
//!
//! Fonte da verdade: `L()`, `bars()` e as animações `l*`/`p*` de `COMMON` em
//! `docs/research/fase5-canvas/anim.py`. As posições do canvas (quadro de 340 × 330, centro em
//! 170, 158, raio 106) viram deslocamentos do centro do menu vezes `unit` ([`crate::motion::ANIM_K`]
//! vezes a escala da tela). As cores fixas do canvas ficam fixas; `accent` é a cor de destaque
//! da paleta do tema (o `t['accent']` de `L()`).
//!
//! O loop é desenhado só com o menu aberto e parado (a abertura terminou), por trás do anel e
//! dos itens; no primeiro quadro do fechamento ele some. Cada desenho é função pura do tempo.
//!
//! Aproximações: o brilho (`box-shadow`) do ponto em órbita e da luz do drive é um círculo
//! maior e translúcido; o gradiente cônico do radar vira dez fatias em degradê; a chuva usa só
//! letras e dígitos (as fontes embutidas são Latin-1, sem katakana); `letter-spacing` e
//! `mix-blend-mode` são ignorados.
use std::f32::consts::{FRAC_PI_2, TAU};

use tiny_skia::{
    Color, GradientStop, LinearGradient, Paint, PathBuilder, PixmapMut, Point, RadialGradient,
    Rect, SpreadMode, Stroke, StrokeDash, Transform,
};
use toolbox_core::theme::{BarsStyle, LoopMotion, Rgba};

use crate::Face;
use crate::motion::Ease;
use crate::skin::{arc, corner_rect, fill, paint, polygon, rounded_rect, wedge};

/// Centro e raio do quadro do canvas.
const CX: f32 = 170.0;
const CY: f32 = 158.0;
const R: f32 = 106.0;

const EASE_IN: Ease = Ease::Bezier(0.42, 0.0, 1.0, 1.0);
const EASE_OUT: Ease = Ease::Bezier(0.0, 0.0, 0.58, 1.0);
const EASE_IN_OUT: Ease = Ease::Bezier(0.42, 0.0, 0.58, 1.0);

/// Onde e com que cor desenhar o loop.
pub(crate) struct LoopCtx<'a> {
    /// Centro do menu no quadro.
    pub center: (f32, f32),
    /// px do canvas → px do quadro.
    pub unit: f32,
    pub accent: Rgba,
    /// Fonte para os loops de texto (chuva, INSERT COIN, dados).
    pub face: Option<&'a Face>,
}

impl LoopCtx<'_> {
    /// Ponto do canvas no quadro.
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.center.0 + (x - CX) * self.unit,
            self.center.1 + (y - CY) * self.unit,
        )
    }

    fn u(&self, v: f32) -> f32 {
        v * self.unit
    }
}

/// Fase (0..1) de uma animação de `dur` s com atraso `delay` s, no instante `t` s. Antes do
/// atraso fica no começo (o `both` do CSS, que nos outros casos dá o mesmo desenho).
fn phase(t: f32, dur: f32, delay: f32) -> f32 {
    if t < delay || dur <= 0.0 {
        0.0
    } else {
        ((t - delay) / dur).rem_euclid(1.0)
    }
}

/// `0%,100% {a} 50% {b}`: quanto do caminho de `a` até `b`, com a curva em cada metade.
fn there_and_back(p: f32, ease: Ease) -> f32 {
    if p < 0.5 {
        ease.apply(p * 2.0)
    } else {
        1.0 - ease.apply((p - 0.5) * 2.0)
    }
}

/// `infinite alternate`: vai e volta a cada `dur` s.
fn alternate(t: f32, dur: f32, ease: Ease) -> f32 {
    let c = (t / dur).max(0.0);
    let f = ease.apply(c.fract());
    if (c.floor() as i64) % 2 == 0 {
        f
    } else {
        1.0 - f
    }
}

/// `steps(2,end)` de `{0% 1} {50% low}` (com o 100% de volta a 1): 1, meio, low, meio.
fn twinkle(p: f32, low: f32) -> f32 {
    let mid = (1.0 + low) / 2.0;
    match (p * 4.0) as u32 {
        0 => 1.0,
        1 => mid,
        2 => low,
        _ => mid,
    }
}

fn hex(rgb: u32) -> Rgba {
    Rgba::new((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
}

fn with_alpha(c: Rgba, a: f32) -> Color {
    Color::from_rgba8(
        c.r,
        c.g,
        c.b,
        (f32::from(c.a) * a.clamp(0.0, 1.0)).round() as u8,
    )
}

fn circle(pix: &mut PixmapMut, (x, y): (f32, f32), r: f32, c: Rgba, alpha: f32) {
    if let Some(path) = PathBuilder::from_circle(x, y, r) {
        fill(pix, &path, c, alpha, Transform::identity());
    }
}

fn ring(
    pix: &mut PixmapMut,
    (x, y): (f32, f32),
    r: f32,
    width: f32,
    c: Rgba,
    alpha: f32,
    dash: Option<StrokeDash>,
) {
    let Some(path) = PathBuilder::from_circle(x, y, r) else {
        return;
    };
    let st = Stroke {
        width,
        line_cap: tiny_skia::LineCap::Round,
        dash,
        ..Stroke::default()
    };
    pix.stroke_path(&path, &paint(c, alpha), &st, Transform::identity(), None);
}

#[allow(clippy::too_many_arguments)] // Quadro, caixa (x, y, largura, altura), cor, opacidade e giro.
fn rect(pix: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, c: Rgba, alpha: f32, t: Transform) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        fill(pix, &PathBuilder::from_rect(r), c, alpha, t);
    }
}

#[allow(clippy::too_many_arguments)] // Quadro, fonte, texto, posição, tamanho, cor e opacidade.
fn text(
    pix: &mut PixmapMut,
    ctx: &LoopCtx,
    s: &str,
    x: f32,
    baseline: f32,
    size: f32,
    c: Rgba,
    a: f32,
) {
    if let Some(face) = ctx.face {
        crate::blit_line(pix, face, s, x, baseline, size, c.rgb(), a.clamp(0.0, 1.0));
    }
}

/// Linhas horizontais de 1 px do canvas a cada 3 px, deslocadas `off` px, no quadro inteiro.
fn scanlines(pix: &mut PixmapMut, ctx: &LoopCtx, off: f32, alpha: f32) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let period = ctx.u(3.0);
    let line = ctx.u(1.0).max(1.0);
    let mut pb = PathBuilder::new();
    let mut y = ctx.center.1 - (ctx.center.1 / period).ceil() * period + ctx.u(off);
    while y < h {
        if let Some(r) = Rect::from_xywh(0.0, y, w, line) {
            pb.push_rect(r);
        }
        y += period;
    }
    if let Some(path) = pb.finish() {
        fill(pix, &path, ctx.accent, alpha, Transform::identity());
    }
}

/// Desenha o loop `kind` `ms` depois de o menu abrir; `k` multiplica os períodos.
pub(crate) fn draw_loop(pix: &mut PixmapMut, kind: LoopMotion, ms: f32, k: f32, ctx: &LoopCtx) {
    let k = if k.is_finite() && k > 0.0 { k } else { 1.0 };
    let t = if ms.is_finite() {
        ms.max(0.0) / 1000.0 / k
    } else {
        0.0
    };
    let a = ctx.accent;
    let center = ctx.center;
    match kind {
        LoopMotion::Breathe => {
            let f = there_and_back(phase(t, 2.4, 0.0), EASE_IN_OUT);
            let (scale, op) = (0.9 + 0.25 * f, 0.45 + 0.5 * f);
            let r = ctx.u(75.0) * scale;
            let stops = vec![
                GradientStop::new(0.0, with_alpha(a, op * 0x55 as f32 / 255.0)),
                GradientStop::new(0.7, with_alpha(a, 0.0)),
                GradientStop::new(1.0, with_alpha(a, 0.0)),
            ];
            let shader = RadialGradient::new(
                Point::from_xy(center.0, center.1),
                Point::from_xy(center.0, center.1),
                r,
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            );
            if let (Some(shader), Some(path)) =
                (shader, PathBuilder::from_circle(center.0, center.1, r))
            {
                let paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                pix.fill_path(
                    &path,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        LoopMotion::Orbit => {
            let ang = phase(t, 4.0, 0.0) * TAU;
            let r = ctx.u(R + 20.0);
            let at = (center.0 + r * ang.sin(), center.1 - r * ang.cos());
            circle(pix, at, ctx.u(9.0), a, 0.25);
            circle(pix, at, ctx.u(4.0), a, 1.0);
        }
        LoopMotion::Ripple => {
            for d in [0.0, 1.2] {
                let e = EASE_OUT.apply(phase(t, 2.4, d));
                let scale = 0.4 + 0.95 * e;
                ring(
                    pix,
                    center,
                    ctx.u(R - 1.0) * scale,
                    ctx.u(2.0) * scale,
                    a,
                    0.8 * (1.0 - e),
                    None,
                );
            }
        }
        LoopMotion::Sweep => {
            let rot = phase(t, 3.0, 0.0) * 360.0;
            let r = ctx.u(R + 30.0);
            for j in 0..10 {
                let a0 = (rot + j as f32 * 5.0).to_radians() - FRAC_PI_2;
                let a1 = (rot + (j + 1) as f32 * 5.0).to_radians() - FRAC_PI_2;
                let alpha = 0x55 as f32 / 255.0 * (1.0 - (j as f32 + 0.5) / 10.0);
                if let Some(w) = wedge(center.0, center.1, 0.5, r, a0, a1) {
                    fill(pix, &w, a, alpha, Transform::identity());
                }
            }
        }
        LoopMotion::Bubbles => {
            for (x, s, d) in [
                (40.0, 14.0, 0.0),
                (90.0, 9.0, 0.8),
                (250.0, 12.0, 0.4),
                (300.0, 8.0, 1.3),
                (200.0, 10.0, 2.0),
                (130.0, 7.0, 1.6),
            ] {
                let p = phase(t, 2.8, d);
                let dy = -280.0 * EASE_IN.apply(p);
                let op = if p < 0.15 {
                    EASE_IN.apply(p / 0.15)
                } else {
                    1.0 - EASE_IN.apply((p - 0.15) / 0.85)
                };
                let at = ctx.p(x + s / 2.0, 300.0 + s / 2.0 + dy);
                ring(pix, at, ctx.u(s / 2.0 - 1.0), ctx.u(2.0), a, op, None);
            }
        }
        LoopMotion::Wobblering => {
            let rot = phase(t, 8.0, 0.0) * TAU;
            // Girar um anel pontilhado é deslocar o tracejado pela volta.
            let r = ctx.u(R + 24.0);
            let dash = StrokeDash::new(vec![ctx.u(3.0), ctx.u(12.0)], -rot * r);
            ring(pix, center, r, ctx.u(3.0), a, 1.0, dash);
        }
        LoopMotion::Shimmer => {
            let rot = phase(t, 3.0, 0.0) * TAU;
            let r = ctx.u(R);
            if let Some(path) = arc(center.0, center.1, r, rot, rot + 70.0 / R) {
                let st = Stroke {
                    width: ctx.u(2.0),
                    line_cap: tiny_skia::LineCap::Round,
                    ..Stroke::default()
                };
                pix.stroke_path(&path, &paint(a, 1.0), &st, Transform::identity(), None);
            }
        }
        LoopMotion::Scanlines => {
            let off = (phase(t, 0.4, 0.0) * 3.0).floor();
            scanlines(pix, ctx, off, 0x14 as f32 / 255.0);
        }
        LoopMotion::Roll => {
            let off = (phase(t, 0.4, 0.0) * 3.0).floor();
            scanlines(pix, ctx, off, 0x12 as f32 / 255.0);
            let top = -40.0 + 370.0 * phase(t, 3.0, 0.0);
            let (_, y0) = ctx.p(0.0, top);
            let (_, y1) = ctx.p(0.0, top + 40.0);
            let stops = vec![
                GradientStop::new(0.0, with_alpha(a, 0.0)),
                GradientStop::new(0.5, with_alpha(a, 0x22 as f32 / 255.0)),
                GradientStop::new(1.0, with_alpha(a, 0.0)),
            ];
            if let (Some(shader), Some(r)) = (
                LinearGradient::new(
                    Point::from_xy(0.0, y0),
                    Point::from_xy(0.0, y1),
                    stops,
                    SpreadMode::Pad,
                    Transform::identity(),
                ),
                Rect::from_xywh(0.0, y0, pix.width() as f32, y1 - y0),
            ) {
                let paint = Paint {
                    shader,
                    ..Paint::default()
                };
                pix.fill_rect(r, &paint, Transform::identity(), None);
            }
        }
        LoopMotion::Rain => {
            let cols: [(f32, &[&str], f32, f32); 4] = [
                (24.0, &["1", "0", "1", "1", "0", "A", "1"], 0.0, 2.4),
                (300.0, &["0", "1", "K", "0", "1", "1"], 0.7, 2.0),
                (56.0, &["1", "1", "0", "S", "0"], 1.4, 2.8),
                (270.0, &["T", "0", "1", "0", "1", "0"], 0.3, 2.2),
            ];
            for (x, lines, d, du) in cols {
                // `steps(10,end)` sobre o ciclo.
                let q = (phase(t, du, d) * 10.0).floor() / 10.0;
                let dy = -100.0 + 430.0 * q;
                let op = if q < 0.1 {
                    0.0
                } else {
                    0.6 * (1.0 - (q - 0.1) / 0.9)
                };
                for (row, s) in lines.iter().enumerate() {
                    let (px, py) = ctx.p(x, dy + row as f32 * 14.0 + 11.0);
                    text(pix, ctx, s, px, py, ctx.u(11.0), a, 0.5 * op);
                }
            }
        }
        LoopMotion::Rotsq => {
            let rot = phase(t, 8.0, 0.0) * 360.0;
            let side = ctx.u(150.0 - 3.0);
            if let Some(r) =
                Rect::from_xywh(center.0 - side / 2.0, center.1 - side / 2.0, side, side)
            {
                let st = Stroke {
                    width: ctx.u(3.0),
                    ..Stroke::default()
                };
                pix.stroke_path(
                    &PathBuilder::from_rect(r),
                    &paint(hex(0x141414), 0.25),
                    &st,
                    Transform::from_rotate_at(rot, center.0, center.1),
                    None,
                );
            }
        }
        LoopMotion::Axislines => {
            let dx = 272.0 * alternate(t, 2.6, EASE_IN_OUT);
            let (x, y) = ctx.p(CX - R - 40.0 + dx, CY - 9.0);
            rect(
                pix,
                x,
                y,
                ctx.u(18.0),
                ctx.u(18.0),
                hex(0xe63946),
                1.0,
                Transform::identity(),
            );
            let dy = 272.0 * alternate(t, 3.2, EASE_IN_OUT);
            circle(
                pix,
                ctx.p(CX, CY - R - 40.0 + 9.0 + dy),
                ctx.u(9.0),
                hex(0x1d3557),
                1.0,
            );
        }
        LoopMotion::Colorblock => {
            for (x, y, c, kind, d) in [
                (20.0, 20.0, 0xe63946, 0, 0.0),
                (296.0, 24.0, 0xf4a300, 1, 0.5),
                (24.0, 286.0, 0x1d3557, 2, 1.0),
            ] {
                let hop = phase(t, 1.5, d) >= 0.5;
                let (cx, cy) = ctx.p(x + 11.0, y + 11.0);
                let s = ctx.u(22.0);
                let tf = if hop {
                    Transform::from_rotate_at(90.0, cx, cy).pre_concat(
                        Transform::from_translate(cx, cy)
                            .pre_scale(1.3, 1.3)
                            .pre_translate(-cx, -cy),
                    )
                } else {
                    Transform::identity()
                };
                let h = s / 2.0;
                let path = match kind {
                    0 => Rect::from_xywh(cx - h, cy - h, s, s).map(PathBuilder::from_rect),
                    1 => PathBuilder::from_circle(cx, cy, h),
                    _ => corner_rect(
                        cx - h,
                        cy - h,
                        s,
                        s,
                        [(h, h), (h, h), (0.0, 0.0), (0.0, 0.0)],
                    ),
                };
                if let Some(path) = path {
                    fill(pix, &path, hex(c), 1.0, tf);
                }
            }
        }
        LoopMotion::Stars => {
            let pts = [
                (30.0, 30.0),
                (300.0, 40.0),
                (60.0, 280.0),
                (290.0, 270.0),
                (170.0, 14.0),
                (20.0, 160.0),
                (322.0, 170.0),
                (110.0, 300.0),
            ];
            for (i, (x, y)) in pts.into_iter().enumerate() {
                let op = twinkle(phase(t, 1.6, i as f32 * 0.25), 0.1);
                let (px, py) = ctx.p(x, y);
                rect(
                    pix,
                    px,
                    py,
                    ctx.u(4.0),
                    ctx.u(4.0),
                    Rgba::new(255, 255, 255, 255),
                    op,
                    Transform::identity(),
                );
            }
        }
        LoopMotion::Marquee => {
            if phase(t, 1.0, 0.0) < 0.5
                && let Some(face) = ctx.face
            {
                let size = ctx.u(8.0);
                let w = crate::text_width(face, "INSERT COIN", size);
                let (_, y) = ctx.p(0.0, 18.0);
                text(
                    pix,
                    ctx,
                    "INSERT COIN",
                    center.0 - w / 2.0,
                    y,
                    size,
                    hex(0xff004d),
                    1.0,
                );
            }
        }
        LoopMotion::Shapes => {
            let float = |dur: f32, d: f32| there_and_back(phase(t, dur, d), EASE_IN_OUT);
            let f1 = float(2.2, 0.0);
            let f2 = float(2.8, 0.6);
            let moved = |(cx, cy): (f32, f32), f: f32| {
                Transform::from_translate(0.0, ctx.u(-10.0) * f)
                    .pre_concat(Transform::from_rotate_at(12.0 * f, cx, cy))
            };
            // Triângulo (40 × 40 em 290, 30).
            let o = ctx.p(290.0, 30.0);
            let pts: Vec<(f32, f32)> = [(20.0, 4.0), (36.0, 34.0), (4.0, 34.0)]
                .iter()
                .map(|(x, y)| (o.0 + ctx.u(*x), o.1 + ctx.u(*y)))
                .collect();
            if let Some(tri) = polygon(&pts) {
                let tf = moved(ctx.p(310.0, 50.0), f1);
                fill(pix, &tri, hex(0xffc75f), 1.0, tf);
                let st = Stroke {
                    width: ctx.u(3.0),
                    ..Stroke::default()
                };
                pix.stroke_path(&tri, &paint(hex(0x1b1b1b), 1.0), &st, tf, None);
            }
            // Anel (26 px, borda 4, em 22, 230).
            let c = ctx.p(35.0, 243.0);
            if let Some(path) = PathBuilder::from_circle(c.0, c.1, ctx.u(11.0)) {
                let st = Stroke {
                    width: ctx.u(4.0),
                    ..Stroke::default()
                };
                pix.stroke_path(&path, &paint(hex(0x845ec2), 1.0), &st, moved(c, f2), None);
            }
            // Quadradinho (16 px em 290, 250); a animação sobrescreve o giro de 30°.
            let c = ctx.p(298.0, 258.0);
            rect(
                pix,
                c.0 - ctx.u(8.0),
                c.1 - ctx.u(8.0),
                ctx.u(16.0),
                ctx.u(16.0),
                hex(0x1b1b1b),
                1.0,
                moved(c, f1),
            );
        }
        LoopMotion::Confetti => {
            let cs = [0xff6f91, 0x00c2a8, 0xffc75f, 0x845ec2];
            for (i, x) in [
                20.0, 60.0, 110.0, 150.0, 200.0, 240.0, 280.0, 320.0, 90.0, 180.0, 260.0, 40.0,
            ]
            .into_iter()
            .enumerate()
            {
                let p = phase(t, 2.6, i as f32 * 0.27);
                let op = if p < 0.1 {
                    p / 0.1
                } else {
                    1.0 - (p - 0.1) / 0.9
                };
                let c = ctx.p(x + 3.0 + 30.0 * p, -10.0 + 5.0 + 330.0 * p);
                let tf = Transform::from_rotate_at(540.0 * p, c.0, c.1);
                rect(
                    pix,
                    c.0 - ctx.u(3.0),
                    c.1 - ctx.u(5.0),
                    ctx.u(6.0),
                    ctx.u(10.0),
                    hex(cs[i % 4]),
                    op,
                    tf,
                );
            }
        }
        LoopMotion::Squiggle => {
            // Ondas de 20 px (quadráticas): x linear, y = 10 ∓ 20·f·(1−f); corre 40 px por segundo,
            // recortada na janela de 300 px.
            let shift = 40.0 * phase(t, 1.0, 0.0);
            let mut pb = PathBuilder::new();
            let mut x = 0.0;
            while x <= 300.0 {
                let u = x + shift;
                let seg = (u / 20.0).floor();
                let f = u / 20.0 - seg;
                let sign = if (seg as i64) % 2 == 0 { 1.0 } else { -1.0 };
                let y = 10.0 - sign * 20.0 * f * (1.0 - f);
                let (px, py) = ctx.p(20.0 + x, 286.0 + y);
                if x == 0.0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
                x += 2.0;
            }
            if let Some(path) = pb.finish() {
                let st = Stroke {
                    width: ctx.u(4.0),
                    line_cap: tiny_skia::LineCap::Round,
                    ..Stroke::default()
                };
                pix.stroke_path(
                    &path,
                    &paint(hex(0x845ec2), 1.0),
                    &st,
                    Transform::identity(),
                    None,
                );
            }
        }
        LoopMotion::Zigzag => {
            let mut pb = PathBuilder::new();
            for j in 0..=15 {
                let (x, y) = (j as f32 * 20.0, if j % 2 == 0 { 20.0 } else { 4.0 });
                let (px, py) = ctx.p(20.0 + x, 286.0 + y);
                if j == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            if let Some(path) = pb.finish() {
                // `stroke-dashoffset` de 0 a −24 por segundo.
                let off = ctx.u(24.0) * (1.0 - phase(t, 1.0, 0.0));
                let st = Stroke {
                    width: ctx.u(4.0),
                    dash: StrokeDash::new(vec![ctx.u(14.0), ctx.u(10.0)], off),
                    ..Stroke::default()
                };
                pix.stroke_path(
                    &path,
                    &paint(hex(0xff6f91), 1.0),
                    &st,
                    Transform::identity(),
                    None,
                );
            }
        }
        LoopMotion::Glitchbars => {
            for (x, y, w, c, d) in [
                (20.0, 60.0, 120.0, 0x00f0ff, 0.0),
                (200.0, 120.0, 110.0, 0xff2a6d, 0.3),
                (60.0, 240.0, 160.0, 0xfcee0a, 0.6),
                (220.0, 200.0, 90.0, 0x00f0ff, 0.9),
            ] {
                let p = phase(t, 1.2, d);
                let dx = if (0.1..0.2).contains(&p) {
                    -6.0
                } else if (0.55..0.6).contains(&p) {
                    8.0
                } else {
                    continue;
                };
                let (px, py) = ctx.p(x + dx, y);
                rect(
                    pix,
                    px,
                    py,
                    ctx.u(w),
                    ctx.u(3.0),
                    hex(c),
                    1.0,
                    Transform::identity(),
                );
            }
        }
        LoopMotion::Rgbsplit => {
            // `lJit` em `steps(2,end)`: (2,0), (−0,5; 0,5), (−3,1), (−1,5; 0,5).
            let jit = |p: f32| match (p * 4.0) as u32 {
                0 => (2.0, 0.0),
                1 => (-0.5, 0.5),
                2 => (-3.0, 1.0),
                _ => (-1.5, 0.5),
            };
            for (p, c) in [
                (phase(t, 0.35, 0.0), 0xff2a6d),
                (1.0 - phase(t, 0.35, 0.17), 0x00f0ff),
            ] {
                let (dx, dy) = jit(p.min(0.999));
                let at = (center.0 + ctx.u(dx), center.1 + ctx.u(dy));
                ring(pix, at, ctx.u(R + 34.0), ctx.u(1.5), hex(c), 0.7, None);
            }
        }
        LoopMotion::Ticker => {
            const TICKER: &str = "0x3F A1 7C // DECODE OK // 0x5E 9B 22 // TEXT_AI // 0x3F A1 7C // DECODE OK // 0x5E 9B 22 // TEXT_AI //";
            if let Some(face) = ctx.face {
                let size = ctx.u(11.0);
                let w = crate::text_width(face, TICKER, size);
                let (x0, y) = ctx.p(0.0, 312.0);
                let x = x0 - w / 2.0 * phase(t, 6.0, 0.0);
                text(pix, ctx, TICKER, x, y, size, hex(0x00f0ff), 1.0);
            }
        }
        LoopMotion::Studs => {
            // Faixa de luz inclinada (−20°) que atravessa o disco em 60% do ciclo e espera.
            let p = phase(t, 2.6, 0.0);
            let f = if p < 0.6 {
                EASE_IN_OUT.apply(p / 0.6)
            } else {
                1.0
            };
            let r = ctx.u(R + 39.0);
            let d = 2.0 * r;
            let left = center.0 - r + mix(-ctx.u(60.0), 1.1 * d, f);
            let stops = vec![
                GradientStop::new(0.0, Color::from_rgba8(255, 255, 255, 0)),
                GradientStop::new(0.5, Color::from_rgba8(255, 255, 255, 89)),
                GradientStop::new(1.0, Color::from_rgba8(255, 255, 255, 0)),
            ];
            let tan = 20f32.to_radians().tan();
            let skew = Transform::from_row(1.0, 0.0, -tan, 1.0, 0.0, 0.0)
                .pre_translate(0.0, -center.1)
                .post_translate(0.0, center.1);
            // Só a faixa, recortada no disco (pintar o disco inteiro com o degradê custava
            // várias vezes mais): a borda esquerda descendo e a direita subindo.
            let band = ctx.u(40.0);
            let rows = 32;
            let edges: Vec<(f32, f32, f32)> = (0..=rows)
                .filter_map(|j| {
                    let y = center.1 - r + 2.0 * r * j as f32 / rows as f32;
                    let chord = (r * r - (y - center.1).powi(2)).max(0.0).sqrt();
                    let shift = -tan * (y - center.1);
                    let xl = (left + shift).max(center.0 - chord);
                    let xr = (left + band + shift).min(center.0 + chord);
                    (xl < xr).then_some((y, xl, xr))
                })
                .collect();
            let mut pb = PathBuilder::new();
            for (k, (y, xl, _)) in edges.iter().enumerate() {
                if k == 0 {
                    pb.move_to(*xl, *y);
                } else {
                    pb.line_to(*xl, *y);
                }
            }
            for (y, _, xr) in edges.iter().rev() {
                pb.line_to(*xr, *y);
            }
            pb.close();
            if let (Some(shader), Some(path)) = (
                LinearGradient::new(
                    Point::from_xy(left, 0.0),
                    Point::from_xy(left + band, 0.0),
                    stops,
                    SpreadMode::Pad,
                    skew,
                ),
                pb.finish(),
            ) {
                let paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                pix.fill_path(
                    &path,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        LoopMotion::Floatbrick => {
            for (x, y, c, dur, d) in [
                (292.0, 26.0, 0x237841, 2.2, 0.0),
                (18.0, 270.0, 0xd01012, 2.8, 0.6),
            ] {
                let f = there_and_back(phase(t, dur, d), EASE_IN_OUT);
                let c0 = ctx.p(x + 15.0, y + 9.0);
                let tf = Transform::from_translate(0.0, ctx.u(-10.0) * f)
                    .pre_concat(Transform::from_rotate_at(12.0 * f, c0.0, c0.1));
                let (px, py) = ctx.p(x, y);
                if let Some(b) = rounded_rect(px, py, ctx.u(30.0), ctx.u(18.0), ctx.u(3.0)) {
                    fill(pix, &b, hex(c), 1.0, tf);
                }
                rect(
                    pix,
                    px,
                    py + ctx.u(14.0),
                    ctx.u(30.0),
                    ctx.u(4.0),
                    Rgba::new(0, 0, 0, 255),
                    0.25,
                    tf,
                );
            }
        }
        LoopMotion::Ditherpat => {
            let p = phase(t, 0.9, 0.0);
            let op = if p < 1.0 / 3.0 {
                0.04
            } else if p < 2.0 / 3.0 {
                0.09
            } else {
                0.02
            };
            dither(pix, ctx, op);
        }
        LoopMotion::Led => {
            let (x, y) = ctx.p(270.0, 296.0);
            if let Some(b) = rounded_rect(x, y, ctx.u(58.0), ctx.u(14.0), ctx.u(3.0)) {
                fill(pix, &b, hex(0xc9c1ab), 1.0, Transform::identity());
            }
            rect(
                pix,
                x + ctx.u(3.0),
                y,
                ctx.u(52.0),
                ctx.u(2.0),
                hex(0xb4ab94),
                1.0,
                Transform::identity(),
            );
            if phase(t, 1.0, 0.0) < 0.5 {
                let at = ctx.p(256.0, 303.0);
                circle(pix, at, ctx.u(7.0), hex(0xf08a24), 0.35);
                circle(pix, at, ctx.u(4.0), hex(0xf08a24), 1.0);
            }
        }
        LoopMotion::Twinkle => {
            for i in 0..8 {
                let ang = ((i as f32 + 0.5) * 45.0).to_radians();
                let r = R + 26.0;
                let at = ctx.p(CX + r * ang.sin(), CY - r * ang.cos());
                let op = twinkle(phase(t, 1.6, i as f32 * 0.2), 0.1);
                circle(pix, at, ctx.u(2.0), a, op);
            }
        }
        LoopMotion::Caret => {
            // No canvas o cursor pisca dentro do centro do tema; aqui, no centro do menu.
            if phase(t, 1.0, 0.0) < 0.5 {
                rect(
                    pix,
                    center.0 - ctx.u(1.0),
                    center.1 - ctx.u(8.0),
                    ctx.u(2.0),
                    ctx.u(16.0),
                    a,
                    1.0,
                    Transform::identity(),
                );
            }
        }
        LoopMotion::None => {}
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Xadrez de 2 px do canvas (`repeating-conic-gradient` em 4 × 4: quadrantes de cima à direita
/// e de baixo à esquerda) no quadro inteiro, direto nos pixels.
fn dither(pix: &mut PixmapMut, ctx: &LoopCtx, op: f32) {
    let cell = ctx.u(2.0).round().max(1.0) as usize;
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let a = (op * 255.0).round() as u32;
    let src = [0x2b, 0x2a, 0x26].map(|c: u32| ((c * a + 127) / 255) as u8);
    let inv = 255 - a;
    let data = pix.data_mut();
    for y in 0..h {
        let top = (y / cell).is_multiple_of(2);
        for x in 0..w {
            let right = !(x / cell).is_multiple_of(2);
            if top != right {
                continue;
            }
            let i = (y * w + x) * 4;
            for c in 0..3 {
                data[i + c] =
                    (u32::from(src[c]) + (u32::from(data[i + c]) * inv + 127) / 255) as u8;
            }
            data[i + 3] = (a + (u32::from(data[i + 3]) * inv + 127) / 255).min(255) as u8;
        }
    }
}

// ------------------------------------------------------------------------- barras da pílula

/// Barras de cada estilo: quantidade, largura, espaço e altura máxima (px lógicos).
pub(crate) fn bars_geometry(style: BarsStyle) -> (usize, f32, f32) {
    match style {
        // O desenho de antes (11 barras de 3 px), que o tema padrão mantém.
        BarsStyle::Bars => (11, 3.0, 3.0),
        BarsStyle::Blocks => (7, 5.0, 4.0),
        BarsStyle::Dots => (3, 7.0, 4.0),
        BarsStyle::Wave => (WAVE.len(), 2.0, 4.0),
    }
}

/// Alturas da onda fina (`bars('wave')`).
const WAVE: [f32; 13] = [
    5.0, 9.0, 14.0, 18.0, 12.0, 7.0, 16.0, 10.0, 6.0, 13.0, 8.0, 15.0, 5.0,
];

/// Largura do grupo de barras, em px lógicos.
pub(crate) fn bars_width(style: BarsStyle) -> f32 {
    let (n, w, gap) = bars_geometry(style);
    n as f32 * w + (n - 1) as f32 * gap
}

/// Desenha as barras de `style` centradas em `cy`, a partir de `x0`. `amplitude(i, n)` dá a
/// altura relativa (0..1) da barra `i`: o nível do microfone (ou a animação de espera)
/// manda, o estilo decide a forma.
#[allow(clippy::too_many_arguments)] // Quadro, estilo, posição, escala, altura, cor e nível.
pub(crate) fn draw_bars(
    pix: &mut PixmapMut,
    style: BarsStyle,
    x0: f32,
    cy: f32,
    scale: f32,
    max_h: f32,
    color: Rgba,
    amplitude: impl Fn(usize, usize) -> f32,
) {
    let (n, w, gap) = bars_geometry(style);
    let (bw, step) = (w * scale, (w + gap) * scale);
    let mut pb = PathBuilder::new();
    for i in 0..n {
        let amp = amplitude(i, n).clamp(0.0, 1.0);
        let x = x0 + i as f32 * step;
        match style {
            BarsStyle::Bars => {
                let bh = (bw + (max_h - bw) * amp).max(bw);
                let r = bw / 2.0;
                let (top, bottom) = (cy - bh / 2.0, cy + bh / 2.0);
                pb.move_to(x, top + r);
                pb.quad_to(x, top, x + r, top);
                pb.quad_to(x + bw, top, x + bw, top + r);
                pb.line_to(x + bw, bottom - r);
                pb.quad_to(x + bw, bottom, x + r, bottom);
                pb.quad_to(x, bottom, x, bottom - r);
                pb.close();
            }
            BarsStyle::Blocks => {
                // `steps(3,end)` com a base fixa: três alturas, crescendo de baixo.
                let full = 14.0 * scale;
                let level = ((amp * 3.0).ceil().max(1.0)) / 3.0;
                let bh = full * level;
                if let Some(r) = Rect::from_xywh(x, cy + full / 2.0 - bh, bw, bh) {
                    pb.push_rect(r);
                }
            }
            BarsStyle::Dots => {
                let r = bw / 2.0;
                pb.push_circle(x + r, cy - 6.0 * scale * amp, r);
            }
            BarsStyle::Wave => {
                let bh =
                    (WAVE.get(i).copied().unwrap_or(WAVE[0]) * scale * (0.3 + 0.7 * amp)).max(bw);
                if let Some(p) = rounded_rect(x, cy - bh / 2.0, bw, bh, scale) {
                    pb.push_path(&p);
                }
            }
        }
    }
    if let Some(path) = pb.finish() {
        fill(pix, &path, color, 1.0, Transform::identity());
    }
}
