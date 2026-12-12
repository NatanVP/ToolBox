//! Medida do desenho por tema: troca de tema (fontes), primeiro quadro e quadros seguintes.
//!
//! `cargo run --release -p toolbox-radial --example theme_bench`
//!
//! - troca: `Skin::new` (lê as fontes do tema; o overlay faz isso ao receber o tema).
//! - primeiro: o 1º quadro do menu numa thread nova (cache de glifos vazio), no instante do
//!   adiantamento da abertura (10 ms).
//! - p50/p99: 3000 quadros com o foco mudando; um terço durante a abertura, o resto parado.
//! - fecha p50/p99: 1000 quadros espalhados pelo fechamento.
//! - Depois, os movimentos com pós-processo (desfoque, matiz, brilho, recorte, separação RGB)
//!   no tema `noturno`: p50/p99 só de quadros animados, abrindo e fechando.
//! - CPU com o menu aberto e parado por 10 s (Task 4): 600 quadros a 60 Hz simulados, com o
//!   cursor parado num item (foco cíclico) e o loop ligado, na versão de fábrica de cada tema
//!   (`docs/research/fase5-canvas/README.md`). Conta só os quadros que o tema pede
//!   ([`Skin::menu_animating`]) e soma o tempo de desenho: ms de CPU por segundo e a fração de
//!   um núcleo. Não conta a cópia para o buffer nem o compositor. No fim, cada loop sozinho
//!   (sem foco) no `noturno`.
//! - Ciclo do ícone no foco (Task 8): por tema, com os glyphs próprios de oito ações, os
//!   quadros a 60 Hz durante o ciclo de cada item em foco contra os mesmos instantes com o
//!   ícone já parado (o cache), e o custo só do glyph do quadro (`render_focus_frame`).
//! - Fusão entre temas (Fase 5, Task 6): por par de temas, 600 quadros espalhados pelos
//!   `FUSION_MS` da fusão. Cada quadro desenha o nível novo sem o fundo, os degraus de
//!   desfoque que faltarem (`FusionBlur`, meia resolução, cada um uma vez por fusão) e a
//!   mistura (`compose_fusion`), como o overlay faz; o nível anterior e os dois fundos ficam
//!   parados e o overlay os desenha uma vez só, no começo (a coluna "anterior" mostra esse
//!   custo único). `--fusao` roda só esta parte.
//! - Fundos (Fase 6, Task 8): `--fundos` roda só esta parte, fora da medida completa. Por
//!   tema, modo (disco, anel, pílulas) e versão (A–D), a mesma CPU parada de 10 s, com foco
//!   e loop de fábrica, e o primeiro quadro parado sem loop nem foco (o que monta o cache do
//!   fundo).
use std::{io, time::Instant};

use toolbox_core::theme::{
    BackdropMode, CloseMotion, LoopMotion, MotionVariant, OpenMotion, ThemeMotion, VariantLetter,
};
use toolbox_radial::{
    FUSION_MS, FusionBlur, FusionLevel, FusionScratch, MenuFrame, RadialIcon, Skin,
    builtin_catalog, compose_fusion, fusion_look, layout, render_menu,
};

const LABELS: [&str; 8] = [
    "Ditado",
    "Copiar",
    "Colar",
    "Histórico",
    "Texto IA",
    "Texto",
    "Imagens",
    "Apps",
];
const FRAMES: usize = 3000;
const CLOSE_FRAMES: usize = 1000;

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn icon(px: u32) -> io::Result<RadialIcon> {
    RadialIcon::new(px, px, [200, 200, 200, 255].repeat((px * px) as usize))
        .ok_or_else(|| io::Error::other("dimensões inválidas do ícone"))
}

fn pixmap(side: u32) -> io::Result<tiny_skia::Pixmap> {
    tiny_skia::Pixmap::new(side, side)
        .ok_or_else(|| io::Error::other("dimensões inválidas do quadro"))
}

fn sorted(mut times: Vec<f64>) -> Vec<f64> {
    times.sort_by(f64::total_cmp);
    times
}

fn report(
    name: &str,
    scale: f32,
    change: Option<f64>,
    first: f64,
    times: Vec<f64>,
    close: Option<Vec<f64>>,
) {
    let times = sorted(times);
    let change = change.map_or_else(|| "     -".to_owned(), |ms| format!("{ms:6.2}"));
    let close = close.map(sorted).map_or_else(
        || "     -       -".to_owned(),
        |c| format!("{:6.3}  {:6.3}", percentile(&c, 0.5), percentile(&c, 0.99)),
    );
    println!(
        "{name:<16} {scale:>3}  {change}  {first:6.2}  {:6.3}  {:6.3}  {close}",
        percentile(&times, 0.5),
        percentile(&times, 0.99)
    );
}

/// Quadros do fechamento: `CLOSE_FRAMES` instantes espalhados por ele, foco fixo.
fn close_times(
    skin: &Skin,
    l: &toolbox_radial::RadialLayout,
    icons: &[Option<&RadialIcon>],
    side: u32,
) -> io::Result<Vec<f64>> {
    let total = skin.close_animation_ms(8);
    let mut p = pixmap(side)?;
    Ok((0..CLOSE_FRAMES)
        .map(|i| {
            let elapsed = (i % 97) as f32 / 97.0 * total;
            let start = Instant::now();
            skin.render_menu_closing(&mut p.as_mut(), l, &LABELS, icons, Some(3), None, elapsed);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|a| a == "--fusao") {
        return fusion();
    }
    if std::env::args().any(|a| a == "--fundos") {
        return backdrops();
    }
    println!("tema             esc   troca  primeiro   p50     p99   fecha p50  p99   (ms)");
    for scale in [1.0_f32, 2.0] {
        let l = layout(8, scale);
        let side = (l.center.0 * 2.0).ceil() as u32;
        // Linha de base: a API antiga (tema padrão), como o overlay desenhava antes dos temas.
        {
            let ic = icon(toolbox_radial::icon_px(&l))?;
            let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
            let first = std::thread::scope(|s| {
                s.spawn(|| -> io::Result<_> {
                    let start = Instant::now();
                    let mut p = pixmap(side)?;
                    render_menu(&mut p.as_mut(), &l, &LABELS, &icons, None, None, 0.083);
                    Ok(start.elapsed().as_secs_f64() * 1000.0)
                })
                .join()
                .map_err(|_| io::Error::other("thread da medição interrompida"))?
            })?;
            let mut p = pixmap(side)?;
            let times = (0..FRAMES)
                .map(|i| {
                    let t = if i % 3 == 0 { 0.5 } else { 1.0 };
                    let start = Instant::now();
                    render_menu(&mut p.as_mut(), &l, &LABELS, &icons, Some(i % 8), None, t);
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            report("(api antiga)", scale, None, first, times, None);
        }
        let catalog = builtin_catalog();
        let names: Vec<String> = catalog.names().map(|(n, _)| n.to_owned()).collect();
        for name in names {
            let theme = catalog.resolve(&name)?;
            let (change, first, skin) = std::thread::scope(|s| {
                s.spawn(|| -> io::Result<_> {
                    let start = Instant::now();
                    let skin = Skin::new(theme);
                    let change = start.elapsed().as_secs_f64() * 1000.0;
                    let ic = icon(skin.icon_px(&l))?;
                    let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
                    let start = Instant::now();
                    let mut p = pixmap(side)?;
                    skin.render_menu(&mut p.as_mut(), &l, &LABELS, &icons, None, None, 10.0);
                    Ok((change, start.elapsed().as_secs_f64() * 1000.0, skin))
                })
                .join()
                .map_err(|_| io::Error::other("thread da medição interrompida"))?
            })?;
            let ic = icon(skin.icon_px(&l))?;
            let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
            let total = skin.open_animation_ms(8);
            let mut p = pixmap(side)?;
            let times = (0..FRAMES)
                .map(|i| {
                    let elapsed = if i % 3 == 0 {
                        (i % 97) as f32 / 97.0 * total
                    } else {
                        total + 1.0
                    };
                    let start = Instant::now();
                    skin.render_menu(
                        &mut p.as_mut(),
                        &l,
                        &LABELS,
                        &icons,
                        Some(i % 8),
                        None,
                        elapsed,
                    );
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            let close = close_times(&skin, &l, &icons, side)?;
            report(&name, scale, Some(change), first, times, Some(close));
        }
    }
    heavy()?;
    idle_cpu()?;
    icon_cycle()?;
    fusion()?;
    Ok(())
}

/// Um nível do quadro da fusão, com o canto a `pad` px da borda do quadro composto.
fn level<'a>(
    backdrop: Option<&'a tiny_skia::Pixmap>,
    body: tiny_skia::PixmapRef<'a>,
    side: u32,
    pad: u32,
) -> FusionLevel<'a> {
    FusionLevel {
        backdrop: backdrop.map(|b| b.as_ref()),
        body,
        size: (side, side),
        origin: (pad as i32, pad as i32),
    }
}

/// Custo por quadro da fusão: os dois níveis e a mistura, como no overlay.
fn fusion() -> Result<(), Box<dyn std::error::Error>> {
    const FUSION_FRAMES: usize = 600;
    println!();
    println!("fusão ({FUSION_MS} ms, {FUSION_FRAMES} quadros por par; ms)");
    println!(
        "de → para                esc  quadro p50   p99   novo p50  mistura p50   p99   anterior (1 vez)"
    );
    let catalog = builtin_catalog();
    let pairs = [
        ("jellykit", "cyberpunk"),
        ("bege", "cyberpunk"),
        ("toolbox", "fosforo"),
        ("noturno", "pixel"),
        ("bauhaus", "memphis"),
    ];
    let frozen = |since_open_ms: f32| MenuFrame {
        since_open_ms,
        ..MenuFrame::default()
    };
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    for scale in [1.0_f32, 2.0] {
        let l = layout(8, scale);
        let side = (l.center.0 * 2.0).ceil() as u32;
        // Como no overlay: o quadro composto tem a folga de 7% para a escala de entrada.
        let pad = (side as f32 * 0.07).ceil() as u32;
        let big = side + 2 * pad;
        for (from, to) in pairs {
            let mut a = Skin::new(catalog.resolve(from)?);
            let mut b = Skin::new(catalog.resolve(to)?);
            a.set_backdrop_apart(true);
            b.set_backdrop_apart(true);
            let ic = icon(a.icon_px(&l))?;
            let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
            let (mut pa, mut pb, mut out) = (pixmap(side)?, pixmap(side)?, pixmap(big)?);
            let (mut ba, mut bb) = (pixmap(side)?, pixmap(side)?);
            let mut scratch = FusionScratch::default();
            let (mut blur_a, mut blur_b) = (FusionBlur::default(), FusionBlur::default());
            // O nível anterior e os fundos ficam parados: o overlay os desenha uma vez, no
            // começo.
            let t = Instant::now();
            let has_a = a.render_backdrop(&mut ba.as_mut(), &l);
            let has_b = b.render_backdrop(&mut bb.as_mut(), &l);
            a.render_menu_frame(
                &mut pa.as_mut(),
                &l,
                &LABELS,
                &icons,
                None,
                None,
                frozen(60_000.0),
            );
            let old = ms(t.elapsed());
            let (mut total, mut new, mut mix) = (Vec::new(), Vec::new(), Vec::new());
            for i in 0..FUSION_FRAMES {
                let at = i as f32 / FUSION_FRAMES as f32 * FUSION_MS;
                let Some(look) = fusion_look(at, FUSION_MS) else {
                    continue;
                };
                let t0 = Instant::now();
                b.render_menu_frame(
                    &mut pb.as_mut(),
                    &l,
                    &LABELS,
                    &icons,
                    None,
                    Some(false),
                    frozen(60_000.0 + at),
                );
                let t1 = Instant::now();
                compose_fusion(
                    &mut out.as_mut(),
                    level(
                        has_a.then_some(&ba),
                        blur_a.body(pa.as_ref(), look.out_blur, scale),
                        side,
                        pad,
                    ),
                    level(
                        has_b.then_some(&bb),
                        blur_b.body(pb.as_ref(), look.in_blur, scale),
                        side,
                        pad,
                    ),
                    &look,
                    &mut scratch,
                );
                let t2 = Instant::now();
                total.push(ms(t2 - t0));
                new.push(ms(t1 - t0));
                mix.push(ms(t2 - t1));
            }
            let (total, new, mix) = (sorted(total), sorted(new), sorted(mix));
            println!(
                "{:<24} {scale:>3}  {:6.3}  {:6.3}   {:6.3}    {:6.3}  {:6.3}   {old:6.3}",
                format!("{from} → {to}"),
                percentile(&total, 0.5),
                percentile(&total, 0.99),
                percentile(&new, 0.5),
                percentile(&mix, 0.5),
                percentile(&mix, 0.99),
            );
        }
    }
    Ok(())
}

fn with_variant(
    name: &str,
    edit: impl FnOnce(&mut MotionVariant),
) -> Result<Skin, Box<dyn std::error::Error>> {
    let mut theme = builtin_catalog().resolve(name)?;
    let mut v = MotionVariant::from_legacy(&theme.animation);
    edit(&mut v);
    theme.motion = ThemeMotion {
        variants: vec![v],
        ..ThemeMotion::default()
    };
    Ok(Skin::new(theme))
}

/// 10 s de menu aberto e parado a 60 Hz: (quadros pedidos, ms de desenho somados, p50, p99).
fn idle_seconds(
    skin: &Skin,
    l: &toolbox_radial::RadialLayout,
    icons: &[Option<&RadialIcon>],
    side: u32,
    hovered: Option<usize>,
) -> io::Result<(usize, f64, f64, f64)> {
    const SECONDS: usize = 10;
    const HZ: usize = 60;
    let open = skin.open_animation_ms(8);
    let mut p = pixmap(side)?;
    let mut times = Vec::new();
    for k in 0..SECONDS * HZ {
        let ms = k as f32 * 1000.0 / HZ as f32;
        let frame = MenuFrame {
            since_open_ms: open + ms,
            since_focus_ms: open + ms,
            closing_ms: None,
            chosen: false,
        };
        // O overlay só desenha quando o quadro anterior pediu outro.
        let focus_icon = hovered.and_then(|h| icons.get(h).copied().flatten());
        if k > 0 && !skin.menu_animating(8, hovered, focus_icon, &frame) {
            continue;
        }
        let start = Instant::now();
        skin.render_menu_frame(&mut p.as_mut(), l, &LABELS, icons, hovered, None, frame);
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    let total: f64 = times.iter().sum();
    let frames = times.len();
    let times = sorted(times);
    Ok((
        frames,
        total,
        percentile(&times, 0.5),
        percentile(&times, 0.99),
    ))
}

/// CPU com o menu aberto e parado por 10 s, por tema e por loop.
fn idle_cpu() -> Result<(), Box<dyn std::error::Error>> {
    println!();
    println!("parado 10 s, 60 Hz          esc  quadros  ms/s   núcleo   p50    p99   (ms)");
    for scale in [1.0_f32, 2.0] {
        let l = layout(8, scale);
        let side = (l.center.0 * 2.0).ceil() as u32;
        let catalog = builtin_catalog();
        for (name, _) in catalog.names() {
            let theme = catalog.resolve(name)?;
            let motion = theme
                .resolved_motion()
                .map_err(|e| io::Error::other(e.join("; ")))?;
            let (ambient, focus) = (motion.ambient, motion.focus);
            let mut skin = Skin::new(theme);
            let ic = icon(skin.icon_px(&l))?;
            let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
            let row = |label: String, r: (usize, f64, f64, f64)| {
                println!(
                    "{label:<27} {scale:>3}  {:>7}  {:5.1}  {:5.2}%  {:5.3}  {:5.3}",
                    r.0,
                    r.1 / 10.0,
                    r.1 / 10.0 / 1000.0 * 100.0,
                    r.2,
                    r.3
                );
            };
            row(
                format!("{name} ({ambient:?}+{focus:?})").to_lowercase(),
                idle_seconds(&skin, &l, &icons, side, Some(3))?,
            );
            // Loop desligado e cursor no centro: só o primeiro quadro.
            skin.set_motion_loop(false);
            row(
                format!("{name} sem loop nem foco"),
                idle_seconds(&skin, &l, &icons, side, None)?,
            );
        }
        let ic = icon(toolbox_radial::icon_px(&l))?;
        let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
        for ambient in LoopMotion::ALL {
            if ambient == LoopMotion::None {
                continue;
            }
            let skin = with_variant("noturno", |v| v.ambient = ambient)?;
            let r = idle_seconds(&skin, &l, &icons, side, None)?;
            println!(
                "{:<27} {scale:>3}  {:>7}  {:5.1}  {:5.2}%  {:5.3}  {:5.3}",
                format!("loop {ambient:?} (noturno)").to_lowercase(),
                r.0,
                r.1 / 10.0,
                r.1 / 10.0 / 1000.0 * 100.0,
                r.2,
                r.3
            );
        }
    }
    Ok(())
}

/// CPU parada por tema, modo e versão do fundo (`--fundos`).
fn backdrops() -> Result<(), Box<dyn std::error::Error>> {
    const MODES: [(BackdropMode, &str); 3] = [
        (BackdropMode::Disco, "disco"),
        (BackdropMode::Anel, "anel"),
        (BackdropMode::Pilulas, "pilulas"),
    ];
    println!(
        "fundo parado 10 s, 60 Hz       esc  quadros  ms/s   núcleo   p50    p99   1º parado (ms)"
    );
    for scale in [1.0_f32, 2.0] {
        let l = layout(8, scale);
        let side = (l.center.0 * 2.0).ceil() as u32;
        let catalog = builtin_catalog();
        for (name, _) in catalog.names() {
            for (mode, mode_name) in MODES {
                for letter in VariantLetter::ALL {
                    let mut skin = Skin::new(catalog.resolve(name)?);
                    skin.set_backdrop(mode, letter);
                    let ic = icon(skin.icon_px(&l))?;
                    let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
                    let busy = idle_seconds(&skin, &l, &icons, side, Some(3))?;
                    // Sem loop nem foco: só o primeiro quadro, que monta as camadas paradas.
                    skin.set_motion_loop(false);
                    let still = idle_seconds(&skin, &l, &icons, side, None)?;
                    println!(
                        "{:<30} {scale:>3}  {:>7}  {:5.1}  {:5.2}%  {:5.3}  {:5.3}  {:6.3}",
                        format!("{name} {mode_name} {letter}"),
                        busy.0,
                        busy.1 / 10.0,
                        busy.1 / 10.0 / 1000.0 * 100.0,
                        busy.2,
                        busy.3,
                        still.1,
                    );
                }
            }
        }
    }
    Ok(())
}

/// Movimentos com pós-processo, só os quadros animados.
fn heavy() -> Result<(), Box<dyn std::error::Error>> {
    println!();
    println!("movimento (noturno)          esc  abre p50   p99   fecha p50  p99   (ms)");
    let cases = [
        (OpenMotion::Spotlight, CloseMotion::Blurout),
        (OpenMotion::Softrise, CloseMotion::Fadeout),
        (OpenMotion::Holo, CloseMotion::Wipeup),
        (OpenMotion::Crt, CloseMotion::Crtoff),
        (OpenMotion::Rgb, CloseMotion::Rgbout),
        (OpenMotion::Glowseq, CloseMotion::Irisclose),
    ];
    for scale in [1.0_f32, 2.0] {
        let l = layout(8, scale);
        let side = (l.center.0 * 2.0).ceil() as u32;
        for (open, close) in cases {
            let mut theme = builtin_catalog().resolve("noturno")?;
            theme.motion = ThemeMotion {
                variants: vec![MotionVariant {
                    open,
                    close,
                    ..MotionVariant::from_legacy(&theme.animation)
                }],
                ..ThemeMotion::default()
            };
            let skin = Skin::new(theme);
            let ic = icon(skin.icon_px(&l))?;
            let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
            let total = skin.open_animation_ms(8);
            let mut p = pixmap(side)?;
            let times = sorted(
                (0..CLOSE_FRAMES)
                    .map(|i| {
                        let elapsed = (1 + i % 97) as f32 / 98.0 * total;
                        let start = Instant::now();
                        skin.render_menu(
                            &mut p.as_mut(),
                            &l,
                            &LABELS,
                            &icons,
                            Some(3),
                            None,
                            elapsed,
                        );
                        start.elapsed().as_secs_f64() * 1000.0
                    })
                    .collect(),
            );
            let close_t = sorted(close_times(&skin, &l, &icons, side)?);
            println!(
                "{:<28} {scale:>3}  {:6.3}  {:6.3}  {:6.3}  {:6.3}",
                format!("{open:?} + {close:?}").to_lowercase(),
                percentile(&times, 0.5),
                percentile(&times, 0.99),
                percentile(&close_t, 0.5),
                percentile(&close_t, 0.99),
            );
        }
    }
    Ok(())
}

/// Ações do menu de fábrica com glyph próprio e ciclo de foco.
const CYCLE_GLYPHS: [&str; 8] = [
    "ditado",
    "copiar",
    "colar",
    "historico",
    "ia",
    "tela",
    "excluir",
    "apps",
];

/// Custo do ciclo do ícone no foco: menu inteiro e só o glyph do quadro.
fn icon_cycle() -> Result<(), Box<dyn std::error::Error>> {
    use toolbox_radial::glyphs;
    println!();
    println!(
        "ícone no foco, 60 Hz       esc  quadros  ciclo p50  p99   parado p50  p99  glyph p50  p99 (ms)"
    );
    let themes = builtin_catalog();
    for scale in [1.0_f32, 2.0] {
        let l = layout(8, scale);
        let side = (l.center.0 * 2.0).ceil() as u32;
        for name in [
            "toolbox",
            "jellykit",
            "comando",
            "fosforo",
            "bauhaus",
            "pixel",
            "memphis",
            "cyberpunk",
            "blocos",
            "bege",
            "noturno",
        ] {
            let theme = themes.resolve(name)?;
            let skin = Skin::new(theme.clone());
            let size = skin.icon_px(&l);
            let mut owned = Vec::new();
            for (i, g) in CYCLE_GLYPHS.iter().enumerate() {
                let normal =
                    RadialIcon::glyph(g, &theme.icons, size, theme.item.icon).ok_or("glyph")?;
                let color = theme
                    .item_focus
                    .icon
                    .get(i)
                    .copied()
                    .unwrap_or(theme.item.icon);
                let focus = RadialIcon::glyph(g, &theme.icons, size, color).ok_or("glyph")?;
                owned.push(RadialIcon::with_focus(normal, focus));
            }
            let icons: Vec<Option<&RadialIcon>> = owned.iter().map(|i| Some(&**i)).collect();
            let open = skin.open_animation_ms(8);
            let mut p = pixmap(side)?;
            let (mut during, mut still) = (Vec::new(), Vec::new());
            for h in 0..8 {
                // Só os quadros que o overlay pediria: o ciclo do ícone em foco.
                let cycle = skin.focus_icon_ms(icons.get(h).copied().flatten());
                let mut k = 0;
                loop {
                    let ms = k as f32 * 1000.0 / 60.0;
                    if ms >= cycle {
                        break;
                    }
                    for (focus_ms, out) in [(ms, &mut during), (ms + 60_000.0, &mut still)] {
                        let frame = MenuFrame {
                            since_open_ms: open + 50.0 + ms,
                            since_focus_ms: focus_ms,
                            closing_ms: None,
                            chosen: false,
                        };
                        let start = Instant::now();
                        skin.render_menu_frame(
                            &mut p.as_mut(),
                            &l,
                            &LABELS,
                            &icons,
                            Some(h),
                            None,
                            frame,
                        );
                        out.push(start.elapsed().as_secs_f64() * 1000.0);
                    }
                    k += 1;
                }
            }
            // Só o glyph: o que o ciclo acrescenta por quadro nos ícones vetoriais.
            let style = glyphs::GlyphStyle::from_tokens(&theme.icons);
            let mut glyph = Vec::new();
            for g in CYCLE_GLYPHS {
                for k in 0..66 {
                    let start = Instant::now();
                    let frame = glyphs::render_focus_frame(
                        g,
                        size,
                        style,
                        theme.item.icon,
                        k as f32 * 1000.0 / 60.0,
                        1.0,
                    );
                    if frame.is_some() {
                        glyph.push(start.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
            let (n, during, still) = (during.len(), sorted(during), sorted(still));
            let glyph = if glyph.is_empty() {
                "     -       -".to_owned()
            } else {
                let g = sorted(glyph);
                format!("{:6.3}  {:6.3}", percentile(&g, 0.5), percentile(&g, 0.99))
            };
            // Rótulo dentro do item (como no `fosforo`): o ícone não é desenhado e não há
            // ciclo, então nenhum quadro foi medido.
            if during.is_empty() {
                println!("{name:<26} {scale:>3}  {n:>7}  sem ciclo de ícone  {glyph}");
                continue;
            }
            println!(
                "{name:<26} {scale:>3}  {n:>7}  {:6.3}  {:6.3}  {:6.3}  {:6.3}  {glyph}",
                percentile(&during, 0.5),
                percentile(&during, 0.99),
                percentile(&still, 0.5),
                percentile(&still, 0.99),
            );
        }
    }
    Ok(())
}
