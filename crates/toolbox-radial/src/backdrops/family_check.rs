//! Conferência comum dos fundos de cada família (só nos testes): as 12 versões de um tema são
//! diferentes entre si, e o Disco A continua o genérico (o fundo da Fase 5). Também a galeria
//! para olhar os desenhos.

use std::collections::HashMap;

use tiny_skia::{Pixmap, PixmapPaint, Transform};
use toolbox_core::theme::{BackdropMode, VariantLetter};

use crate::skin::Skin;
use crate::{builtin_catalog, layout};

/// As famílias com desenhos próprios.
pub(crate) const FAMILIES: [&str; 11] = [
    "toolbox",
    "comando",
    "noturno",
    "jellykit",
    "memphis",
    "bauhaus",
    "fosforo",
    "pixel",
    "bege",
    "cyberpunk",
    "blocos",
];

pub(super) const MODES: [BackdropMode; 3] = [
    BackdropMode::Disco,
    BackdropMode::Anel,
    BackdropMode::Pilulas,
];

const LABELS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];

pub(super) fn skin(name: &str, mode: BackdropMode, letter: VariantLetter) -> Skin {
    let mut skin = Skin::new(builtin_catalog().resolve(name).expect(name));
    skin.set_backdrop(mode, letter);
    skin
}

/// Lado do tile de um menu de 8 itens na escala `scale`.
pub(super) fn tile_side(scale: f32) -> u32 {
    (layout(8, scale).center.0 * 2.0).ceil() as u32
}

/// Só o fundo, como a fusão o pede, na escala 1.
pub(super) fn backdrop(skin: &Skin) -> Pixmap {
    let mut p = Pixmap::new(tile_side(1.0), tile_side(1.0)).expect("pixmap");
    skin.render_backdrop(&mut p.as_mut(), &layout(8, 1.0));
    p
}

/// Menu de 8 itens parado, com o item `hovered` em foco, na escala `scale`.
pub(super) fn menu_at(skin: &Skin, hovered: Option<usize>, scale: f32) -> Pixmap {
    let l = layout(8, scale);
    let mut p = Pixmap::new(tile_side(scale), tile_side(scale)).expect("pixmap");
    let after = skin.open_animation_ms(8) + 1.0;
    skin.render_menu(
        &mut p.as_mut(),
        &l,
        &LABELS,
        &[None; 8],
        hovered,
        None,
        after,
    );
    p
}

/// Menu de 8 itens parado, na escala 1: o fundo como a pessoa o vê.
pub(super) fn menu(skin: &Skin, hovered: Option<usize>) -> Pixmap {
    menu_at(skin, hovered, 1.0)
}

/// FNV-1a: estável entre versões do Rust, ao contrário do `DefaultHasher`.
pub(super) fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// Os 12 fundos do tema `name` dão 12 hashes diferentes, sozinhos e no menu inteiro (o que
/// pega uma versão que o menu deixasse de fora), todas as versões além do Disco A
/// desenham algo, e o Disco A é igual ao do mesmo tema sem família (o genérico).
pub(super) fn assert_variants_distinct(name: &str) {
    let mut seen: HashMap<u64, String> = HashMap::new();
    let mut seen_menu: HashMap<u64, String> = HashMap::new();
    for mode in MODES {
        for letter in VariantLetter::ALL {
            let what = format!("{name} {mode:?} {letter}");
            let s = skin(name, mode, letter);
            if let Some(other) = seen_menu.insert(fnv(menu(&s, None).data()), what.clone()) {
                panic!("{what} igual a {other} no menu");
            }
            let p = backdrop(&s);
            // O Disco A é o genérico; a versão que acompanha o foco põe o principal por
            // quadro (o cursor do Bege D), coberto pelos testes dela.
            let family = s.theme().family.clone();
            if (mode, letter) != (BackdropMode::Disco, VariantLetter::A)
                && !super::follows_focus(&family, mode, letter)
            {
                // Pega a versão vazia, sem cobrar tamanho: a mais discreta (os pontos
                // minúsculos nos vãos do Noturno D, como pede o spec) tem ~150 px.
                let drawn = p.pixels().iter().filter(|c| c.alpha() > 0).count();
                assert!(drawn > 100, "{what}: quase nada desenhado ({drawn} px)");
            }
            if let Some(other) = seen.insert(fnv(p.data()), what.clone()) {
                panic!("{what} igual a {other}");
            }
        }
    }
    let mut theme = builtin_catalog().resolve(name).expect(name);
    theme.family = "sem-familia".to_owned();
    let mut generic = Skin::new(theme);
    generic.set_backdrop(BackdropMode::Disco, VariantLetter::A);
    let own = skin(name, BackdropMode::Disco, VariantLetter::A);
    assert_eq!(
        backdrop(&own).data(),
        backdrop(&generic).data(),
        "{name}: disco A"
    );
}

/// Galeria para olhar os desenhos: em `TOOLBOX_GALLERY`, um PPM por tema, com os 12
/// menus (modos nas linhas, letras nas colunas) sobre um cinza médio.
fn gallery(names: &[&str]) {
    let Ok(dir) = std::env::var("TOOLBOX_GALLERY") else {
        return;
    };
    let side = tile_side(1.0);
    for name in names {
        let mut sheet = Pixmap::new(side * 4, side * 3).expect("folha");
        sheet.fill(tiny_skia::Color::from_rgba8(118, 122, 128, 255));
        for (row, mode) in MODES.into_iter().enumerate() {
            for (col, letter) in VariantLetter::ALL.into_iter().enumerate() {
                let m = menu(&skin(name, mode, letter), Some(2));
                sheet.draw_pixmap(
                    col as i32 * side as i32,
                    row as i32 * side as i32,
                    m.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
        let mut out = format!("P6\n{} {}\n255\n", sheet.width(), sheet.height()).into_bytes();
        for px in sheet.pixels() {
            let c = px.demultiply();
            out.extend([c.red(), c.green(), c.blue()]);
        }
        std::fs::write(format!("{dir}/{name}.ppm"), out).expect("galeria");
    }
}

#[test]
#[ignore = "gera imagens para olhar; rode com TOOLBOX_GALLERY=<pasta>"]
fn backdrop_gallery() {
    gallery(&FAMILIES);
}

/// Pixels com algo na moldura de 1 px do pixmap: o desenho chegou à borda do tile.
fn touches_edge(p: &Pixmap) -> usize {
    let (w, h) = (p.width() as usize, p.height() as usize);
    p.pixels()
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            let (x, y) = (i % w, i / w);
            c.alpha() > 0 && (x == 0 || y == 0 || x + 1 == w || y + 1 == h)
        })
        .count()
}

#[test]
fn no_backdrop_reaches_the_tile_edge() {
    // Todos os temas (com e sem família própria), as 12 versões, nas escalas 1 e 2: o fundo
    // sozinho e o menu parado com o foco no item 2 deixam a moldura de 1 px do tile vazia.
    let names = std::iter::once("toolbox").chain(crate::BUILTIN_THEMES.iter().map(|(n, _)| *n));
    for name in names {
        for mode in MODES {
            for letter in VariantLetter::ALL {
                let s = skin(name, mode, letter);
                for scale in [1.0, 2.0] {
                    let what = format!("{name} {mode:?} {letter} {scale}×");
                    let side = tile_side(scale);
                    let mut bd = Pixmap::new(side, side).expect("pixmap");
                    s.render_backdrop(&mut bd.as_mut(), &layout(8, scale));
                    assert_eq!(touches_edge(&bd), 0, "{what}: fundo na borda do tile");
                    let m = menu_at(&s, Some(2), scale);
                    assert_eq!(touches_edge(&m), 0, "{what}: menu na borda do tile");
                }
            }
        }
    }
}

/// Rótulos de verdade, mais largos que as letras da galeria: pegam o que passa perto deles.
const WORDS: [&str; 8] = [
    "Copiar", "Colar", "Gravar", "Buscar", "Janela", "Notas", "Tela", "Ditado",
];

/// Menu parado com os rótulos `WORDS`, sobre o cinza da galeria, em luminância (0 a 1).
fn lum_menu(
    theme: &toolbox_core::theme::Theme,
    mode: BackdropMode,
    letter: VariantLetter,
    apart: bool,
) -> Vec<f32> {
    let mut s = Skin::new(theme.clone());
    s.set_backdrop(mode, letter);
    s.set_backdrop_apart(apart);
    let side = tile_side(1.0);
    let mut m = Pixmap::new(side, side).expect("pixmap");
    let after = s.open_animation_ms(8) + 1.0;
    s.render_menu(
        &mut m.as_mut(),
        &layout(8, 1.0),
        &WORDS,
        &[None; 8],
        None,
        None,
        after,
    );
    let mut sheet = Pixmap::new(side, side).expect("folha");
    sheet.fill(tiny_skia::Color::from_rgba8(118, 122, 128, 255));
    sheet.draw_pixmap(
        0,
        0,
        m.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    sheet
        .pixels()
        .iter()
        .map(|c| {
            let c = c.demultiply();
            (0.2126 * f32::from(c.red())
                + 0.7152 * f32::from(c.green())
                + 0.0722 * f32::from(c.blue()))
                / 255.0
        })
        .collect()
}

/// Item (0 a 7) mais perto do pixel `i` do tile, pelo ângulo.
fn nearest_item(i: usize) -> usize {
    let side = tile_side(1.0) as usize;
    let l = layout(8, 1.0);
    let (x, y) = ((i % side) as f32, (i / side) as f32);
    let a = (y - l.center.1).atan2(x - l.center.0) + std::f32::consts::FRAC_PI_2;
    (a / (std::f32::consts::TAU / 8.0)).round().rem_euclid(8.0) as usize
}

#[test]
fn backdrops_keep_labels_legible() {
    // O fundo de uma família não pode apagar os rótulos. Em cada pixel do texto, o contraste
    // com o que está atrás dele é comparado com o menor de dois: o do fundo genérico do modo
    // (o tema sem família) e o do menu sem fundo (só a área de trabalho). O pixel "perde" se
    // cai abaixo de LEGIBLE disso; um rótulo não pode perder mais que MAX_LOST do texto
    // (6%: uma linha ou um enfeite cruzando o texto passa disso; serrilhado, não).
    const LEGIBLE: f32 = 0.5;
    const MAX_LOST: f32 = 0.06;
    let mut worst = Vec::new();
    for name in FAMILIES {
        let theme = builtin_catalog().resolve(name).expect(name);
        let mut bare_theme = theme.clone();
        bare_theme.label.color.a = 0;
        bare_theme.label.focus_color.a = 0;
        let mut generic = theme.clone();
        generic.family = "sem-familia".to_owned();
        let mut generic_bare = bare_theme.clone();
        generic_bare.family = "sem-familia".to_owned();
        for mode in MODES {
            let ref_full = lum_menu(&generic, mode, VariantLetter::A, false);
            let ref_bare = lum_menu(&generic_bare, mode, VariantLetter::A, false);
            let mask: Vec<usize> = (0..ref_full.len())
                .filter(|&i| (ref_full[i] - ref_bare[i]).abs() > 0.2)
                .collect();
            if mask.is_empty() {
                continue;
            }
            for letter in VariantLetter::ALL {
                let full = lum_menu(&theme, mode, letter, false);
                let bare = lum_menu(&bare_theme, mode, letter, false);
                // Sem o fundo (só a área de trabalho atrás): a versão pode tirar a faixa de
                // baixo do rótulo; o que não pode é desenhar por cima dele.
                let none_full = lum_menu(&theme, mode, letter, true);
                let none_bare = lum_menu(&bare_theme, mode, letter, true);
                let mut lost = [0u32; 8];
                let mut total = [0u32; 8];
                for &i in &mask {
                    let k = nearest_item(i);
                    total[k] += 1;
                    let want = (ref_full[i] - ref_bare[i])
                        .abs()
                        .min((none_full[i] - none_bare[i]).abs());
                    if (full[i] - bare[i]).abs() < LEGIBLE * want {
                        lost[k] += 1;
                    }
                }
                let share = (0..8)
                    .filter(|&k| total[k] > 0)
                    .map(|k| lost[k] as f32 / total[k] as f32)
                    .fold(0.0f32, f32::max);
                worst.push((share, format!("{name} {mode:?} {letter}")));
            }
        }
    }
    for (share, what) in worst {
        assert!(
            share <= MAX_LOST,
            "{what}: {:.0}% do texto de um rótulo perdeu o contraste",
            share * 100.0
        );
    }
}
