//! Texturas dos ícones do editor do menu. A ordem de busca é a do menu radial: o glyph
//! próprio quando o nome (ou o apelido freedesktop) tem desenho aprovado; senão, o ícone do
//! tema do sistema; sem nenhum dos dois, a página desenha a inicial do nome.
//!
//! Cada textura é rasterizada uma vez por (nome, tamanho em pixels, cor) e reaproveitada nos
//! quadros seguintes; a ausência também fica guardada, para não procurar de novo a cada quadro.

use std::{collections::HashMap, sync::Arc};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use toolbox_core::theme::{IconTokens, Rgba, Theme};
use toolbox_radial::{RadialIcon, glyphs};

/// Menor e maior lado rasterizado, em pixels físicos.
const MIN_SIDE: u32 = 8;
const MAX_SIDE: u32 = 256;
/// Teto de texturas guardadas; passou disso, recomeça (a página usa poucas dezenas).
const CACHE_MAX: usize = 512;

/// Busca de um ícone do sistema já rasterizado, `lado`×`lado`.
type SystemLookup = Box<dyn FnMut(&str, u32) -> Option<Arc<RadialIcon>>>;

/// De onde veio a textura de um ícone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconSource {
    /// Desenho aprovado do ToolBox, tingido com a cor pedida.
    Glyph,
    /// Ícone do tema freedesktop, nas cores originais.
    System,
}

/// Textura pronta para desenhar.
#[derive(Clone)]
pub struct IconTexture {
    pub handle: TextureHandle,
    pub source: IconSource,
}

/// (nome, lado, cor, só o tema do sistema?)
type Key = (String, u32, Color32, bool);

pub struct IconCache {
    tokens: IconTokens,
    system: SystemLookup,
    textures: HashMap<Key, Option<IconTexture>>,
}

impl IconCache {
    /// Glyphs com o tratamento do tema de fábrica; o tema do sistema só é lido no primeiro
    /// ícone que não tem glyph.
    pub fn new() -> Self {
        let mut icons: Option<toolbox_linux::icons::Icons> = None;
        Self::with_system(
            Theme::toolbox().icons,
            Box::new(move |name, side| {
                icons
                    .get_or_insert_with(toolbox_linux::icons::Icons::new)
                    .get(name, side)
            }),
        )
    }

    fn with_system(tokens: IconTokens, system: SystemLookup) -> Self {
        Self {
            tokens,
            system,
            textures: HashMap::new(),
        }
    }

    /// Desenha um glyph do ToolBox com a textura neutra compartilhada entre as cores.
    pub fn paint_glyph(
        &mut self,
        painter: &egui::Painter,
        rect: egui::Rect,
        name: &str,
        tint: Color32,
    ) {
        let ctx = painter.ctx();
        let side_px = (rect.width() * ctx.pixels_per_point()).round() as u32;
        if let Some(icon) = self.texture(ctx, Some(name), side_px, Color32::WHITE) {
            painter.image(
                icon.handle.id(),
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                tint,
            );
        }
    }

    /// Textura do ícone com `side_px` pixels de lado; `None` quando não há glyph nem ícone do
    /// sistema com esse nome (aí cabe à página desenhar a inicial).
    pub fn texture(
        &mut self,
        ctx: &egui::Context,
        icon: Option<&str>,
        side_px: u32,
        tint: Color32,
    ) -> Option<IconTexture> {
        self.lookup(ctx, icon, side_px, tint, false)
    }

    /// Ícone de aplicativo: sempre o do tema do sistema, mesmo quando o nome tem glyph (o
    /// Konsole usa `utilities-terminal`), como o menu radial faz com abrir app.
    pub fn app_texture(
        &mut self,
        ctx: &egui::Context,
        icon: Option<&str>,
        side_px: u32,
    ) -> Option<IconTexture> {
        self.lookup(ctx, icon, side_px, Color32::TRANSPARENT, true)
    }

    fn lookup(
        &mut self,
        ctx: &egui::Context,
        icon: Option<&str>,
        side_px: u32,
        tint: Color32,
        app: bool,
    ) -> Option<IconTexture> {
        let name = icon.map(str::trim).filter(|name| !name.is_empty())?;
        let side = side_px.clamp(MIN_SIDE, MAX_SIDE);
        let glyph = if app { None } else { glyphs::find(name) };
        // Ícone do sistema não é tingido: a cor não entra na chave e não duplica textura.
        let color = if glyph.is_some() {
            tint
        } else {
            Color32::TRANSPARENT
        };
        let key = (name.to_owned(), side, color, app);
        if let Some(hit) = self.textures.get(&key) {
            return hit.clone();
        }
        if self.textures.len() >= CACHE_MAX {
            self.textures.clear();
        }
        let raster = match glyph {
            Some(glyph) => RadialIcon::glyph(glyph.name, &self.tokens, side, rgba(tint))
                .map(|icon| (icon, IconSource::Glyph)),
            None => (self.system)(name, side).map(|icon| (icon, IconSource::System)),
        };
        let texture = raster.map(|(icon, source)| IconTexture {
            handle: ctx.load_texture(
                format!("menu-icon:{name}:{side}:{:?}:{app}", color.to_array()),
                image(&icon),
                TextureOptions::LINEAR,
            ),
            source,
        });
        self.textures.insert(key, texture.clone());
        texture
    }
}

fn rgba(color: Color32) -> Rgba {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Rgba::new(r, g, b, a)
}

/// O `RadialIcon` já vem com alfa pré-multiplicado, o mesmo formato do `Color32`.
fn image(icon: &RadialIcon) -> ColorImage {
    ColorImage::from_rgba_premultiplied(
        [icon.width() as usize, icon.height() as usize],
        icon.rgba(),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;

    /// Buscas feitas ao "tema do sistema" falso: (nome, lado).
    pub(crate) type Calls = Rc<RefCell<Vec<(String, u32)>>>;

    /// Cache com um "tema do sistema" falso que só conhece `firefox` e `utilities-terminal` e
    /// anota cada busca.
    pub(crate) fn cache() -> (IconCache, Calls) {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        let cache = IconCache::with_system(
            Theme::toolbox().icons,
            Box::new(move |name, side| {
                log.borrow_mut().push((name.to_owned(), side));
                matches!(name, "firefox" | "utilities-terminal").then(|| {
                    Arc::new(
                        RadialIcon::new(side, side, vec![255; (side * side * 4) as usize])
                            .expect("buffer do tamanho certo"),
                    )
                })
            }),
        );
        (cache, calls)
    }

    #[test]
    fn glyph_names_and_aliases_use_the_toolbox_drawing() {
        let ctx = egui::Context::default();
        let (mut icons, calls) = cache();
        for name in ["copiar", "edit-copy", "audio-input-microphone", "gaveta"] {
            let texture = icons
                .texture(&ctx, Some(name), 32, Color32::WHITE)
                .expect("glyph");
            assert_eq!(texture.source, IconSource::Glyph, "{name}");
            assert_eq!(texture.handle.resolution(), [32, 32]);
        }
        assert!(calls.borrow().is_empty(), "glyph não consulta o sistema");
    }

    #[test]
    fn names_without_glyph_fall_back_to_the_system_theme() {
        let ctx = egui::Context::default();
        let (mut icons, calls) = cache();
        let texture = icons
            .texture(&ctx, Some("firefox"), 40, Color32::WHITE)
            .expect("ícone do sistema");
        assert_eq!(texture.source, IconSource::System);
        assert!(
            icons
                .texture(&ctx, Some("nao-existe"), 40, Color32::WHITE)
                .is_none()
        );
        assert!(icons.texture(&ctx, None, 40, Color32::WHITE).is_none());
        assert!(
            icons
                .texture(&ctx, Some("  "), 40, Color32::WHITE)
                .is_none()
        );
        assert_eq!(
            *calls.borrow(),
            [("firefox".to_owned(), 40), ("nao-existe".to_owned(), 40)]
        );
    }

    #[test]
    fn app_icons_come_from_the_system_even_when_the_name_has_a_glyph() {
        let ctx = egui::Context::default();
        let (mut icons, calls) = cache();
        // O Konsole grava `utilities-terminal`, que é o glyph `terminal` numa ação.
        let app = icons
            .app_texture(&ctx, Some("utilities-terminal"), 32)
            .expect("ícone do sistema");
        assert_eq!(app.source, IconSource::System);
        let action = icons
            .texture(&ctx, Some("utilities-terminal"), 32, Color32::WHITE)
            .expect("glyph");
        assert_eq!(action.source, IconSource::Glyph);
        assert_ne!(app.handle.id(), action.handle.id());
        // App sem ícone no sistema fica sem textura (a página desenha a inicial).
        assert!(icons.app_texture(&ctx, Some("copiar"), 32).is_none());
        // O mesmo pedido de novo não consulta o sistema outra vez.
        icons.app_texture(&ctx, Some("utilities-terminal"), 32);
        assert_eq!(
            *calls.borrow(),
            [
                ("utilities-terminal".to_owned(), 32),
                ("copiar".to_owned(), 32)
            ]
        );
    }

    #[test]
    fn each_name_size_and_color_is_rasterized_once() {
        let ctx = egui::Context::default();
        let (mut icons, calls) = cache();
        let first = icons
            .texture(&ctx, Some("copiar"), 24, Color32::WHITE)
            .expect("glyph");
        for _ in 0..5 {
            let again = icons
                .texture(&ctx, Some("copiar"), 24, Color32::WHITE)
                .expect("glyph");
            assert_eq!(again.handle.id(), first.handle.id());
            icons.texture(&ctx, Some("firefox"), 24, Color32::WHITE);
            icons.texture(&ctx, Some("firefox"), 24, Color32::RED);
            icons.texture(&ctx, Some("nao-existe"), 24, Color32::WHITE);
        }
        // Ausência e ícone do sistema ficam em cache, e a cor não muda o ícone do sistema.
        assert_eq!(calls.borrow().len(), 2);
        // Outra cor ou outro tamanho geram outra textura do glyph.
        let red = icons
            .texture(&ctx, Some("copiar"), 24, Color32::RED)
            .expect("glyph");
        assert_ne!(red.handle.id(), first.handle.id());
        let big = icons
            .texture(&ctx, Some("copiar"), 48, Color32::WHITE)
            .expect("glyph");
        assert_ne!(big.handle.id(), first.handle.id());
        assert_eq!(big.handle.resolution(), [48, 48]);
        assert_eq!(icons.textures.len(), 5);
    }

    #[test]
    fn sizes_are_clamped() {
        let ctx = egui::Context::default();
        let (mut icons, _) = cache();
        let tiny = icons
            .texture(&ctx, Some("copiar"), 1, Color32::WHITE)
            .expect("glyph");
        assert_eq!(tiny.handle.resolution(), [MIN_SIDE as usize; 2]);
        let huge = icons
            .texture(&ctx, Some("copiar"), 10_000, Color32::WHITE)
            .expect("glyph");
        assert_eq!(huge.handle.resolution(), [MAX_SIDE as usize; 2]);
    }
}
