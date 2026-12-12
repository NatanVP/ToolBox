//! Fundo do menu: os três modos (disco, anel, só pílulas) e as versões de cada família.
//!
//! O desenho é parado: [`draw`] entra no cache do fundo do menu (as camadas do menu parado em
//! [`crate::skin`]) e não custa nada por quadro. Só o que acompanha o foco ([`draw_focus`]) é
//! desenhado de novo, e só nas versões que pedem isso ([`follows_focus`]).
//!
//! A família do tema (`Theme::family`) escolhe o desenho. Uma família sem a versão pedida cai
//! na versão A genérica do modo ([`generic`]), que funciona em qualquer tema.

mod bauhaus;
mod bege;
mod blocos;
mod comando;
mod cyberpunk;
#[cfg(test)]
mod family_check;
mod fosforo;
mod generic;
mod jellykit;
mod memphis;
mod noturno;
mod pixel;
mod shapes;
mod toolbox;

/// As famílias com desenhos próprios, para os testes de toda família.
#[cfg(test)]
pub(crate) use family_check::FAMILIES;

use tiny_skia::{PixmapMut, Transform};
use toolbox_core::theme::{BackdropMode, Theme, VariantLetter};

use crate::Face;

/// Geometria de um item (pílula) do menu, em px físicos.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ItemGeom {
    /// Centro do item.
    pub(crate) center: (f32, f32),
    /// Ângulo polar do item a partir do centro do menu, em radianos (0 à direita, sentido
    /// horário na tela; o item zero fica no topo, em −π/2).
    pub(crate) angle: f32,
    /// Largura e altura do item em repouso.
    pub(crate) size: (f32, f32),
}

/// Tudo que um desenho de fundo precisa saber, em px físicos.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BackdropCtx<'a> {
    /// Centro do menu no tile.
    pub(crate) center: (f32, f32),
    /// Raio interno e externo da faixa das pílulas (as fatias, no visual original).
    pub(crate) inner: f32,
    pub(crate) outer: f32,
    /// Raio do disco (ou meio lado do painel) do modo disco.
    pub(crate) plate: f32,
    /// Escala do layout (px físicos por px lógico).
    pub(crate) scale: f32,
    /// Lado do tile do menu: nada pode passar dele.
    pub(crate) tile: f32,
    pub(crate) theme: &'a Theme,
    pub(crate) items: &'a [ItemGeom],
    /// O tema usa painel (quadrado) em vez de disco.
    pub(crate) panel: bool,
    /// Opacidade do fundo inteiro (abertura e fechamento), de 0 a 1.
    pub(crate) alpha: f32,
    /// Fonte dos números e rótulos do fundo (a dos selos do tema).
    pub(crate) face: Option<&'a Face>,
}

impl BackdropCtx<'_> {
    /// Maior raio que cabe no tile com 2 px lógicos de folga.
    pub(crate) fn max_radius(&self) -> f32 {
        self.tile / 2.0 - 2.0 * self.scale
    }
}

/// Uma pílula do menu, para o que vai junto dela ([`draw_pill`]): índice, centro e tamanho
/// (px físicos, antes do `transform` do desenho). Em foco, já crescida e subida.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PillBox {
    pub(crate) index: usize,
    pub(crate) center: (f32, f32),
    pub(crate) size: (f32, f32),
}

impl PillBox {
    /// A pílula `index` em repouso, como o fundo parado a vê.
    pub(crate) fn at_rest(index: usize, item: &ItemGeom) -> Self {
        Self {
            index,
            center: item.center,
            size: item.size,
        }
    }

    /// A geometria da pílula, com o ângulo dela no menu.
    pub(crate) fn geom(&self, ctx: &BackdropCtx) -> ItemGeom {
        let angle = ctx.items.get(self.index).map_or(0.0, |i| i.angle);
        ItemGeom {
            center: self.center,
            angle,
            size: self.size,
        }
    }
}

/// A versão desenha algo atrás de cada pílula (sombra, halo, tecla, selo, gota, adesivo,
/// forma): o menu o desenha junto de cada pílula ([`draw_pill`]), com o movimento e o foco
/// dela, e o fundo parado o deixa de fora. Só o fundo à parte da fusão
/// (`Skin::render_backdrop`) o desenha com [`draw`], em repouso. Os enfeites que não são de
/// uma pílula (constelação, trilhos, linhas-guia, pontos nos vãos) continuam parados.
pub(crate) fn per_pill(family: &str, mode: BackdropMode, letter: VariantLetter) -> bool {
    use BackdropMode::{Anel, Pilulas};
    use VariantLetter::{A, B, C, D};
    match (family, mode, letter) {
        // A sombra A, de toda família, e as versões feitas de uma peça por pílula.
        (_, Pilulas, A)
        | ("toolbox", Pilulas, C)
        | ("comando", Anel, B)
        | ("comando", Pilulas, B | C)
        | ("noturno", Pilulas, C)
        | ("jellykit", Pilulas, C)
        | ("memphis", Pilulas, D)
        | ("bauhaus", Pilulas, B)
        | ("fosforo", Pilulas, B | C)
        | ("pixel", Pilulas, B | C)
        | ("bege", Pilulas, B | C | D)
        | ("cyberpunk", Pilulas, B)
        | ("blocos", Pilulas, B | D) => true,
        (
            "toolbox" | "comando" | "noturno" | "jellykit" | "memphis" | "bauhaus" | "fosforo"
            | "pixel" | "bege" | "cyberpunk" | "blocos",
            _,
            _,
        ) => false,
        // Sem versão própria: a Pílulas A genérica em toda letra.
        (_, mode, _) => mode == Pilulas,
    }
}

/// O que vai atrás da pílula `pill` na versão `letter` do modo `mode` (só nas versões em
/// que [`per_pill`] é `true`). `ctx.alpha` é a opacidade da pílula.
pub(crate) fn draw_pill(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    pill: PillBox,
    t: Transform,
) {
    if ctx.alpha <= 0.0 {
        return;
    }
    let drawn = match ctx.theme.family.as_str() {
        "toolbox" => toolbox::draw_pill(pix, ctx, mode, letter, pill, t),
        "comando" => comando::draw_pill(pix, ctx, mode, letter, pill, t),
        "noturno" => noturno::draw_pill(pix, ctx, mode, letter, pill, t),
        "jellykit" => jellykit::draw_pill(pix, ctx, mode, letter, pill, t),
        "memphis" => memphis::draw_pill(pix, ctx, mode, letter, pill, t),
        "bauhaus" => bauhaus::draw_pill(pix, ctx, mode, letter, pill, t),
        "cyberpunk" => cyberpunk::draw_pill(pix, ctx, mode, letter, pill, t),
        "blocos" => blocos::draw_pill(pix, ctx, mode, letter, pill, t),
        "fosforo" | "pixel" | "bege" => {
            // O desenho delas percorre `ctx.items`: só com esta pílula, sai só o dela.
            let one = [pill.geom(ctx)];
            let ctx = BackdropCtx {
                items: &one,
                ..*ctx
            };
            match ctx.theme.family.as_str() {
                "fosforo" => fosforo::draw(pix, &ctx, mode, letter, t),
                "pixel" => pixel::draw(pix, &ctx, mode, letter, t),
                _ => bege::draw(pix, &ctx, mode, letter, t),
            }
        }
        _ => false,
    };
    if !drawn {
        generic::pill_shadow(pix, pill.center, pill.size, ctx.scale, ctx.alpha, t);
    }
}

/// Nome curto da versão `letter` do modo `mode` na família `family`, para os cartões da janela
/// (tirado do catálogo de fundos do spec da Fase 6). Família sem nomes próprios (os temas do
/// usuário caem na família de origem; um tema avulso, em nenhuma) usa os da versão genérica.
pub fn variant_name(family: &str, mode: BackdropMode, letter: VariantLetter) -> &'static str {
    use BackdropMode::{Anel, Disco, Pilulas};
    let names: [&'static str; 4] = match (family, mode) {
        ("toolbox", Disco) => [
            "Disco liso",
            "Grade polar",
            "Vidro com borda ciano",
            "Mostrador",
        ],
        ("toolbox", Anel) => [
            "Faixa com borda ciano",
            "Radar",
            "Trilho duplo",
            "Arcos por fatia",
        ],
        ("toolbox", Pilulas) => [
            "Sombra suave",
            "Constelação",
            "Halo ciano",
            "Trilho pontilhado",
        ],
        ("jellykit", Disco) => [
            "Disco liso",
            "Gelatina com brilho",
            "Borda de nuvem",
            "Poá pastel",
        ],
        ("jellykit", Anel) => [
            "Rosquinha com cobertura",
            "Rosquinha com granulado",
            "Anel de bolhas",
            "Anel em ondas",
        ],
        ("jellykit", Pilulas) => [
            "Sombra rosa macia",
            "Bolhas soltas",
            "Gotas",
            "Estrelas e corações",
        ],
        ("comando", Disco) => [
            "Disco liso",
            "Vidro escuro",
            "Grade de pontos",
            "Números de atalho",
        ],
        ("comando", Anel) => [
            "Faixa escura",
            "Teclas",
            "Guia tracejada",
            "Rótulos de atalho",
        ],
        ("comando", Pilulas) => [
            "Teclas com sombra",
            "Selo do atalho",
            "Sombra longa",
            "Linha-guia",
        ],
        ("fosforo", Disco) => ["Scanlines", "Tubo CRT", "ASCII apagado", "Osciloscópio"],
        ("fosforo", Anel) => [
            "Anel de scanlines",
            "Anel de caracteres",
            "Onda senoidal",
            "Colchetes",
        ],
        ("fosforo", Pilulas) => [
            "Brilho de fósforo",
            "Caixas ASCII",
            "Prompt",
            "Ligações pontilhadas",
        ],
        ("bauhaus", Disco) => [
            "Disco liso",
            "Quadrantes primários",
            "Semicírculo e barra",
            "Anéis alternados",
        ],
        ("bauhaus", Anel) => [
            "Anel preto grosso",
            "Três arcos primários",
            "Moldura quadrada",
            "Formas alternadas",
        ],
        ("bauhaus", Pilulas) => [
            "Sombra deslocada",
            "Forma de cor",
            "Linhas radiais",
            "Grande arco",
        ],
        ("pixel", Disco) => [
            "Disco liso",
            "Degraus e estrelas",
            "Chão de tijolos",
            "Grade de pixels",
        ],
        ("pixel", Anel) => [
            "Anel em degraus",
            "Anel de moedas",
            "Anel de tijolos",
            "Pista tracejada",
        ],
        ("pixel", Pilulas) => [
            "Sombra dura",
            "Botão de fliperama",
            "Setas para o centro",
            "Trilha de pontos",
        ],
        ("memphis", Disco) => [
            "Confete",
            "Borda em zigue-zague",
            "Listras diagonais",
            "Meio disco",
        ],
        ("memphis", Anel) => [
            "Cobrinhas",
            "Anel de confete",
            "Anel listrado",
            "Bolinhas pretas",
        ],
        ("memphis", Pilulas) => [
            "Sombra sólida",
            "Cobrinhas soltas",
            "Formas soltas",
            "Adesivos",
        ],
        ("cyberpunk", Disco) => [
            "Disco liso",
            "HUD com cantoneiras",
            "Grade hexagonal",
            "Varredura com dados",
        ],
        ("cyberpunk", Anel) => [
            "HUD segmentado",
            "Anel de hexágonos",
            "Mira",
            "Circuito impresso",
        ],
        ("cyberpunk", Pilulas) => [
            "Chanfro neon",
            "Colchetes de mira",
            "Trilhas de circuito",
            "Códigos",
        ],
        ("blocos", Disco) => ["Disco liso", "Placa com pinos", "Peças 2×2", "Mosaico"],
        ("blocos", Anel) => [
            "Tijolos encaixados",
            "Placas com pinos",
            "Peças alternadas",
            "Peças redondas",
        ],
        ("blocos", Pilulas) => [
            "Tijolo com pinos",
            "Sombra em 3D",
            "Pinos soltos",
            "Placa por pílula",
        ],
        ("bege", Disco) => [
            "Disco liso",
            "Janela retrô",
            "Bisel em relevo",
            "Pontilhado",
        ],
        ("bege", Anel) => [
            "Moldura com bisel",
            "Janelinhas",
            "Anel pontilhado",
            "Disquetes",
        ],
        ("bege", Pilulas) => [
            "Botões com bisel",
            "Janelas minúsculas",
            "Sombra pontilhada",
            "Cursor de seta",
        ],
        ("noturno", Disco) => ["Disco liso", "Luz do topo", "Borda roxa", "Pontos esparsos"],
        ("noturno", Anel) => ["Anel fino", "Anel duplo", "Brilho roxo", "Arcos com vãos"],
        ("noturno", Pilulas) => [
            "Sombra difusa",
            "Linha finíssima",
            "Halo no foco",
            "Pontos nos vãos",
        ],
        // A genérica desenha a versão A em toda letra: o mesmo nome nas quatro.
        (_, Disco) => ["Disco liso"; 4],
        (_, Anel) => ["Faixa lisa"; 4],
        (_, Pilulas) => ["Sombra suave"; 4],
    };
    names[letter.index()]
}

/// Chama `one` com cada pílula em repouso: o fundo parado de uma versão por pílula, como a
/// fusão o pede. `false` sem pílulas.
pub(super) fn each_pill(ctx: &BackdropCtx, mut one: impl FnMut(PillBox)) -> bool {
    for (i, item) in ctx.items.iter().enumerate() {
        one(PillBox::at_rest(i, item));
    }
    !ctx.items.is_empty()
}

/// Desenha o fundo no modo `mode`, versão `letter`. `true` se algo foi desenhado.
pub(crate) fn draw(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    transform: Transform,
) -> bool {
    if ctx.alpha <= 0.0 {
        return false;
    }
    if let Some(drawn) = draw_family(pix, ctx, mode, letter, transform) {
        return drawn;
    }
    generic::draw(pix, ctx, mode, transform)
}

/// Desenho próprio da família do tema; `None` quando ela não tem a versão (cai no genérico).
fn draw_family(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    transform: Transform,
) -> Option<bool> {
    let drawn = match ctx.theme.family.as_str() {
        "toolbox" => toolbox::draw(pix, ctx, mode, letter, transform),
        "comando" => comando::draw(pix, ctx, mode, letter, transform),
        "noturno" => noturno::draw(pix, ctx, mode, letter, transform),
        "jellykit" => jellykit::draw(pix, ctx, mode, letter, transform),
        "memphis" => memphis::draw(pix, ctx, mode, letter, transform),
        "bauhaus" => bauhaus::draw(pix, ctx, mode, letter, transform),
        // Fósforo, Arcade e Bege decidem tudo, até onde caem no genérico.
        "fosforo" => return Some(fosforo::draw(pix, ctx, mode, letter, transform)),
        "pixel" => return Some(pixel::draw(pix, ctx, mode, letter, transform)),
        "bege" => return Some(bege::draw(pix, ctx, mode, letter, transform)),
        "cyberpunk" => cyberpunk::draw(pix, ctx, mode, letter, transform),
        "blocos" => blocos::draw(pix, ctx, mode, letter, transform),
        _ => false,
    };
    drawn.then_some(true)
}

/// O desenho próprio substitui também o prato legado (`ring.style` disc e panel), que seria
/// opaco por cima dele. Cada família decide; as outras mantêm o prato.
pub(crate) fn replaces_plate(family: &str, mode: BackdropMode, letter: VariantLetter) -> bool {
    match family {
        "bege" => bege::replaces_plate(mode, letter),
        "blocos" => blocos::replaces_plate(mode, letter),
        _ => false,
    }
}

/// A versão acompanha o item em foco: o menu parado chama [`draw_focus`] a cada quadro.
/// Nenhuma versão genérica acompanha o foco.
pub(crate) fn follows_focus(family: &str, mode: BackdropMode, letter: VariantLetter) -> bool {
    match family {
        "noturno" => noturno::follows_focus(mode, letter),
        "bege" => mode == BackdropMode::Pilulas && letter == VariantLetter::D,
        _ => false,
    }
}

/// A parte do fundo que depende do item em foco, por cima do fundo parado e por baixo do loop.
/// Só faz algo nas versões em que [`follows_focus`] é `true`. `focused` é a pílula em foco
/// como o menu a desenha: crescida e subida.
pub(crate) fn draw_focus(
    pix: &mut PixmapMut,
    ctx: &BackdropCtx,
    mode: BackdropMode,
    letter: VariantLetter,
    focused: Option<PillBox>,
    transform: Transform,
) {
    if ctx.alpha <= 0.0 || !follows_focus(&ctx.theme.family, mode, letter) {
        return;
    }
    match ctx.theme.family.as_str() {
        "noturno" => noturno::draw_focus(pix, ctx, mode, letter, focused, transform),
        "bege" => bege::draw_focus(pix, ctx, focused, transform),
        _ => {}
    }
}

// -------------------------------------------------------------------- faixa do anel

/// Folga da faixa do anel em volta das pílulas, em px lógicos.
pub(super) const RING_MARGIN: f32 = 8.0;

/// Raios (interno, externo) da faixa do modo anel: de `inner − 8` a `outer + 8`, sem passar
/// do tile. Fora do modo disco, o prato do anel do tema (`ring.style` disc e panel) fica
/// recortado nela.
pub(crate) fn ring_band(ctx: &BackdropCtx) -> (f32, f32) {
    let m = RING_MARGIN * ctx.scale;
    let outer = (ctx.outer + m).min(ctx.max_radius());
    let inner = (ctx.inner - m).clamp(0.0, outer);
    (inner, outer)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{FRAC_PI_2, TAU};

    use tiny_skia::Pixmap;
    use toolbox_core::theme::{BackdropMode, RingStyle, VariantLetter};

    use crate::skin::{ITEM_RADIUS, Skin};
    use crate::{RadialLayout, builtin_catalog, layout};

    const LABELS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];
    const MODES: [BackdropMode; 3] = [
        BackdropMode::Disco,
        BackdropMode::Anel,
        BackdropMode::Pilulas,
    ];

    fn skin(name: &str, mode: BackdropMode, letter: VariantLetter) -> Skin {
        let mut skin = Skin::new(builtin_catalog().resolve(name).expect(name));
        skin.set_backdrop(mode, letter);
        skin
    }

    fn names() -> Vec<String> {
        let mut names: Vec<String> = builtin_catalog()
            .names()
            .map(|(n, _)| n.to_owned())
            .collect();
        if !names.iter().any(|n| n == "toolbox") {
            names.push("toolbox".to_owned());
        }
        names
    }

    /// Só o fundo, como a fusão o pede.
    fn backdrop(skin: &Skin, l: &RadialLayout) -> Pixmap {
        let side = (l.center.0 * 2.0).ceil() as u32;
        let mut p = Pixmap::new(side, side).expect("pixmap");
        skin.render_backdrop(&mut p.as_mut(), l);
        p
    }

    /// Menu de 8 itens parado, sem foco e sem loop.
    fn menu(skin: &Skin, l: &RadialLayout) -> Pixmap {
        let side = (l.center.0 * 2.0).ceil() as u32;
        let mut p = Pixmap::new(side, side).expect("pixmap");
        let icons = [None; 8];
        let after = skin.open_animation_ms(8) + 1.0;
        skin.render_menu(&mut p.as_mut(), l, &LABELS, &icons, None, None, after);
        p
    }

    fn alpha(p: &Pixmap, x: f32, y: f32) -> u8 {
        p.pixel(x.round() as u32, y.round() as u32)
            .expect("dentro")
            .alpha()
    }

    /// FNV-1a: estável entre versões do Rust, ao contrário do `DefaultHasher`.
    fn fnv(data: &[u8]) -> u64 {
        data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
        })
    }

    #[test]
    fn fosforo_variants_are_distinct() {
        super::family_check::assert_variants_distinct("fosforo");
    }

    #[test]
    fn pixel_variants_are_distinct() {
        super::family_check::assert_variants_distinct("pixel");
    }

    #[test]
    fn bege_variants_are_distinct() {
        super::family_check::assert_variants_distinct("bege");
    }

    #[test]
    fn every_variant_has_a_distinct_name() {
        use super::variant_name;
        // A genérica (tema sem família própria): o nome dela em toda letra.
        for (mode, name) in MODES
            .into_iter()
            .zip(["Disco liso", "Faixa lisa", "Sombra suave"])
        {
            for l in VariantLetter::ALL {
                assert_eq!(variant_name("sem-familia", mode, l), name);
            }
        }
        for family in super::FAMILIES {
            for mode in MODES {
                let names: Vec<&str> = VariantLetter::ALL
                    .into_iter()
                    .map(|l| variant_name(family, mode, l))
                    .collect();
                for (l, n) in VariantLetter::ALL.into_iter().zip(&names) {
                    assert!(!n.trim().is_empty(), "{family} {mode:?} {l}: sem nome");
                }
                let mut unique = names.clone();
                unique.sort_unstable();
                unique.dedup();
                assert_eq!(
                    unique.len(),
                    4,
                    "{family} {mode:?}: nomes repetidos {names:?}"
                );
            }
        }
    }

    #[test]
    fn only_per_pill_versions_go_with_each_pill() {
        use super::per_pill;
        use BackdropMode::{Anel, Disco, Pilulas};
        use VariantLetter::{A, B, C, D};
        // Sem versão própria (outra família): a sombra genérica, em toda letra de Pílulas.
        for l in [A, B, C, D] {
            assert!(per_pill("sem-familia", Pilulas, l));
            assert!(!per_pill("sem-familia", Anel, l));
        }
        // Das famílias próprias, a sombra A e as versões feitas de uma peça por pílula
        // (halo, selo, sombra longa, base, gota, adesivo, forma). Os enfeites que não são
        // de uma pílula ficam parados.
        let own = [
            ("toolbox", [true, false, true, false]),
            ("comando", [true, true, true, false]),
            ("noturno", [true, false, true, false]),
            ("jellykit", [true, false, true, false]),
            ("memphis", [true, false, false, true]),
            ("bauhaus", [true, true, false, false]),
            ("fosforo", [true, true, true, false]),
            ("pixel", [true, true, true, false]),
            ("bege", [true, true, true, true]),
            ("cyberpunk", [true, true, false, false]),
            ("blocos", [true, true, false, true]),
        ];
        for (family, expected) in own {
            for (l, e) in [A, B, C, D].into_iter().zip(expected) {
                assert_eq!(per_pill(family, Pilulas, l), e, "{family} {l}");
                assert!(!per_pill(family, Disco, l), "{family} disco {l}");
            }
        }
        // No anel, só as teclas do Comando B, uma por pílula.
        assert!(per_pill("comando", Anel, B));
        for family in [
            "toolbox",
            "noturno",
            "jellykit",
            "memphis",
            "bauhaus",
            "fosforo",
            "pixel",
            "bege",
            "cyberpunk",
            "blocos",
        ] {
            assert!(!per_pill(family, Anel, B));
        }
    }

    #[test]
    fn anel_center_and_corners_are_transparent() {
        let l = layout(8, 1.0);
        let p = backdrop(&skin("pixel", BackdropMode::Anel, VariantLetter::A), &l);
        assert_eq!(alpha(&p, 196.0, 196.0), 0, "centro");
        assert_eq!(alpha(&p, 1.0, 1.0), 0, "canto do tile");
        assert_eq!(alpha(&p, 390.0, 390.0), 0, "canto oposto");
        // No meio da faixa, entre dois itens (o fundo vale mesmo sem item em cima).
        let a = TAU / 16.0 - FRAC_PI_2;
        let (x, y) = (196.0 + ITEM_RADIUS * a.cos(), 196.0 + ITEM_RADIUS * a.sin());
        assert!(alpha(&p, x, y) > 0, "meio da faixa");
        // E a faixa não vira disco: entre o centro e a faixa também é transparente.
        assert_eq!(alpha(&p, 196.0, 196.0 - 60.0), 0, "dentro do anel");
    }

    #[test]
    fn anel_in_panel_theme_is_a_frame() {
        let l = layout(8, 1.0);
        let p = backdrop(&skin("bege", BackdropMode::Anel, VariantLetter::A), &l);
        assert_eq!(alpha(&p, 196.0, 196.0), 0, "centro");
        assert_eq!(alpha(&p, 1.0, 1.0), 0, "canto do tile");
        assert!(alpha(&p, 196.0, 196.0 - ITEM_RADIUS) > 0, "faixa de cima");
        // Na diagonal, a moldura quadrada passa do círculo dos itens.
        let d = (ITEM_RADIUS + 20.0) / 2f32.sqrt();
        assert!(alpha(&p, 196.0 + d, 196.0 + d) > 0, "canto da moldura");
    }

    #[test]
    fn pilulas_has_no_plate() {
        let l = layout(8, 1.0);
        for name in names() {
            let p = backdrop(&skin(&name, BackdropMode::Pilulas, VariantLetter::A), &l);
            assert_eq!(alpha(&p, 196.0, 196.0), 0, "{name}: centro");
            // As fatias do visual original se encostam: não há vão entre elas.
            let theme = builtin_catalog().resolve(&name).expect("tema");
            if theme.ring.style == RingStyle::Slices {
                continue;
            }
            // A meio caminho entre os itens 0 e 1.
            let (a0, a1) = (-FRAC_PI_2, TAU / 8.0 - FRAC_PI_2);
            let x = 196.0 + ITEM_RADIUS * (a0.cos() + a1.cos()) / 2.0;
            let y = 196.0 + ITEM_RADIUS * (a0.sin() + a1.sin()) / 2.0;
            assert_eq!(alpha(&p, x, y), 0, "{name}: entre dois itens");
        }
        // Mas há sombra: o modo não é igual a "nada".
        let p = backdrop(&skin("pixel", BackdropMode::Pilulas, VariantLetter::A), &l);
        assert!(
            p.pixels().iter().any(|c| c.alpha() > 0),
            "sombra das pílulas"
        );
    }

    #[test]
    fn disco_a_matches_phase5_hash() {
        // Hashes do menu parado e do fundo sozinho, tirados do código da Fase 5 antes do
        // módulo `backdrops` existir.
        let expected = [
            (
                "toolbox",
                0x0b1a_ebee_0fb7_0a00_u64,
                0xdca4_e982_bc37_3725_u64,
            ),
            ("pixel", 0x9c0d_3187_63e3_e9bc, 0xd4de_5d1d_596a_8f90),
            ("memphis", 0x0a1e_10fd_d761_7ef1, 0x4ac2_3b8a_9542_704c),
        ];
        let l = layout(8, 1.0);
        for (name, menu_hash, backdrop_hash) in expected {
            let s = skin(name, BackdropMode::Disco, VariantLetter::A);
            assert_eq!(fnv(menu(&s, &l).data()), menu_hash, "{name}: menu");
            assert_eq!(fnv(backdrop(&s, &l).data()), backdrop_hash, "{name}: fundo");
        }
    }

    #[test]
    fn skin_default_follows_theme_backdrop_keys() {
        let mut theme = builtin_catalog().resolve("pixel").expect("pixel");
        let l = layout(8, 1.0);
        let disco = backdrop(&Skin::new(theme.clone()), &l);
        theme.backdrop.mode = Some(BackdropMode::Anel);
        let anel = backdrop(&Skin::new(theme), &l);
        assert_eq!(
            anel.data(),
            backdrop(&skin("pixel", BackdropMode::Anel, VariantLetter::A), &l).data()
        );
        assert_ne!(anel.data(), disco.data());
    }

    #[test]
    fn set_backdrop_invalidates_still_cache() {
        let l = layout(8, 1.0);
        let mut s = skin("pixel", BackdropMode::Disco, VariantLetter::A);
        let disco = menu(&s, &l);
        s.set_backdrop(BackdropMode::Anel, VariantLetter::A);
        let anel = menu(&s, &l);
        assert_ne!(disco.data(), anel.data());
        assert_eq!(alpha(&anel, 196.0, 196.0), 0);
        assert!(alpha(&disco, 196.0, 196.0) > 0);
    }

    #[test]
    fn all_variants_stay_inside_tile_at_scale_2() {
        let l = layout(8, 2.0);
        let side = (l.center.0 * 2.0).ceil() as u32;
        for name in names() {
            for mode in MODES {
                for letter in VariantLetter::ALL {
                    // O mesmo menu sem fundo, no mesmo modo e versão: referência das pílulas
                    // (a versão decide se o prato do tema fica, `replaces_plate`).
                    let mut bare = skin(&name, mode, letter);
                    bare.set_backdrop_apart(true);
                    let bare = menu(&bare, &l);
                    let s = skin(&name, mode, letter);
                    let what = format!("{name} {mode:?} {letter}");
                    // Nada encosta na borda do tile (o que encostasse estaria cortado).
                    let back = backdrop(&s, &l);
                    for i in 0..side {
                        for (x, y) in [(i, 0), (i, side - 1), (0, i), (side - 1, i)] {
                            let a = back.pixel(x, y).map_or(0, |c| c.alpha());
                            assert_eq!(a, 0, "{what}: borda do tile em ({x}, {y})");
                        }
                    }
                    // Nenhuma pílula coberta: onde o item é opaco, nada muda.
                    let full = menu(&s, &l);
                    for (b, f) in bare.pixels().iter().zip(full.pixels()) {
                        if b.alpha() == 255 {
                            assert_eq!(b, f, "{what}: fundo por cima de uma pílula");
                        }
                    }
                }
            }
        }
    }
}
