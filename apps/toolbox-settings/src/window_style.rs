//! Visual da janela de configurações e do Estúdio: o "Adesivo", fixo, tirado das cores do
//! ícone Valete cursor (`docs/research/icone/valete-cursor-tile.svg`). Creme no fundo,
//! branco nos cartões e campos, azul-noite no texto, nas bordas grossas e na sombra dura,
//! âmbar no botão principal e na aba ativa, verde-água nos interruptores e chips. A versão
//! escura ([`ADESIVO_ESCURO`]) troca o creme por azul-noite e vale quando o esquema de cores
//! do sistema é escuro ([`SchemeWatch`]); não há opção na configuração.
//! `settings.window_theme` ficou de legado: é lido e ignorado. Os temas do menu radial não
//! passam por aqui.
//!
//! A janela desenha numa thread só (a do egui): a paleta do quadro fica num `thread_local`,
//! trocada no começo de cada quadro por [`set_current`], sem passar por cada função de desenho.

use std::cell::Cell;

use eframe::egui::{self, Color32, CornerRadius, Role, Shadow, Stroke};

/// Ícone das janelas (Configurações e Estúdio): o "Valete cursor" de 128 px embutido no
/// binário. No Wayland o compositor costuma usar o `Icon=` do .desktop achado pelo app id; este
/// vale onde a janela informa o próprio ícone. `None` só se o PNG embutido não decodificar.
pub fn app_window_icon() -> Option<egui::IconData> {
    let icon = toolbox_linux::app_icon::rgba(128)?;
    Some(egui::IconData {
        rgba: icon.pixels,
        width: icon.width,
        height: icon.height,
    })
}

/// Cores e forma da janela.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowPalette {
    pub font_body: &'static str,
    pub font_title: &'static str,
    pub radius: f32,
    pub radius_card: f32,
    pub border_width: f32,
    /// Sombra dos cartões.
    pub shadow: Option<Shadow>,
    pub primary_border: Color32,
    /// Sombra do botão principal e da aba ativa.
    pub primary_shadow: Option<Shadow>,

    /// Fundo atrás dos painéis.
    pub bg: Color32,
    /// Painel principal (conteúdo das páginas).
    pub panel: Color32,
    /// Campos e cartões.
    pub surface: Color32,
    /// Trilhos desligados, rodapés e realces.
    pub surface_2: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// Botão principal e aba ativa.
    pub accent: Color32,
    /// Texto sobre o destaque e sobre o destaque secundário.
    pub accent_text: Color32,
    /// Destaque secundário: interruptores ligados e chips de tecla.
    pub accent_2: Color32,
    /// O destaque como texto, traço fino ou anel de foco sobre o fundo e os cartões. No
    /// Adesivo é o azul-noite: o âmbar só vale como preenchimento (1,8:1 sobre o creme).
    pub accent_ink: Color32,
    pub danger: Color32,
    /// Texto de erro legível sobre o painel.
    pub danger_text: Color32,
    /// Fundo escuro: os widgets padrão do egui usam o modo escuro.
    pub dark: bool,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Azul-noite do ícone: texto, bordas e sombra dura.
const NIGHT: Color32 = rgb(0x171b2e);

/// O visual da janela (prancha D do protótipo).
pub const ADESIVO: WindowPalette = WindowPalette {
    bg: rgb(0xf6f1e7),
    panel: rgb(0xf6f1e7),
    surface: rgb(0xffffff),
    // Creme um tom abaixo: trilho desligado e realce sobre o creme.
    surface_2: rgb(0xebe3d2),
    border: NIGHT,
    text: NIGHT,
    muted: rgb(0x4a5163),
    accent: rgb(0xf2a93b),
    accent_text: NIGHT,
    accent_2: rgb(0x2bb3a3),
    accent_ink: NIGHT,
    font_body: "Inter",
    font_title: "Rubik",
    radius: 12.0,
    radius_card: 16.0,
    border_width: 2.5,
    shadow: Some(Shadow {
        offset: [5, 5],
        blur: 0,
        spread: 0,
        color: NIGHT,
    }),
    primary_border: NIGHT,
    primary_shadow: Some(Shadow {
        offset: [3, 3],
        blur: 0,
        spread: 0,
        color: NIGHT,
    }),
    danger: rgb(0xe5484d),
    danger_text: rgb(0xb4232a),
    dark: false,
};

/// Fundo e sombra dura da Adesivo escura.
const INK: Color32 = rgb(0x07080c);

/// A Adesivo no esquema escuro (prancha "Escuro" do protótipo): mesma forma e mesmos
/// destaques, fundo azul-noite e texto creme.
pub const ADESIVO_ESCURO: WindowPalette = WindowPalette {
    bg: rgb(0x171a23),
    panel: rgb(0x171a23),
    surface: rgb(0x222736),
    surface_2: rgb(0x2f3547),
    border: INK,
    text: rgb(0xf3ecdf),
    muted: rgb(0xaeb5c7),
    accent: rgb(0xf2a93b),
    accent_text: rgb(0x1b2033),
    accent_2: rgb(0x2bb3a3),
    // No escuro o âmbar passa como texto e anel de foco (mais de 5:1 sobre os três fundos).
    accent_ink: rgb(0xf2a93b),
    shadow: Some(Shadow {
        offset: [5, 5],
        blur: 0,
        spread: 0,
        color: INK,
    }),
    primary_border: INK,
    primary_shadow: Some(Shadow {
        offset: [3, 3],
        blur: 0,
        spread: 0,
        color: INK,
    }),
    danger_text: rgb(0xff8a8d),
    dark: true,
    ..ADESIVO
};

impl WindowPalette {
    /// A paleta da janela: a Adesivo, clara ou escura conforme o esquema do sistema, qualquer
    /// que seja `settings.window_theme`.
    pub const fn active(dark: bool) -> Self {
        if dark { ADESIVO_ESCURO } else { ADESIVO }
    }
}

/// O esquema da janela: o do `kdeglobals` (`kde`), senão o que o egui recebe do sistema
/// (`system`), senão claro.
pub fn is_dark(kde: Option<bool>, system: Option<egui::Theme>) -> bool {
    kde.or(system.map(|t| t == egui::Theme::Dark))
        .unwrap_or(false)
}

/// Leitor do esquema do KDE. Nos testes, nenhum: eles nunca leem o `kdeglobals` de verdade.
fn system_reader() -> fn() -> Option<bool> {
    #[cfg(not(test))]
    {
        toolbox_linux::kde::window_scheme_is_dark_now
    }
    #[cfg(test)]
    {
        || None
    }
}

/// Acompanha o esquema do sistema sem polling: lê o `kdeglobals` no primeiro quadro e de novo
/// só quando a janela ganha o foco (a pessoa foi trocar o esquema e voltou).
pub struct SchemeWatch {
    read: fn() -> Option<bool>,
    /// Esquema imposto (capturas de tela no KWin isolado); `None`: o do sistema.
    forced: Option<bool>,
    /// Última leitura; `None` por fora: ainda não leu.
    kde: Option<Option<bool>>,
    focused: bool,
}

impl SchemeWatch {
    pub fn system() -> Self {
        Self::with_reader(system_reader())
    }

    pub fn with_reader(read: fn() -> Option<bool>) -> Self {
        Self {
            read,
            forced: None,
            kde: None,
            focused: false,
        }
    }

    /// Impõe o esquema (`Some(true)`: escuro) ou volta ao do sistema (`None`).
    #[cfg(test)]
    pub fn force(&mut self, dark: Option<bool>) {
        self.forced = dark;
    }

    /// A paleta deste quadro.
    pub fn palette(&mut self, ctx: &egui::Context) -> WindowPalette {
        let focused = ctx.input(|i| i.focused);
        if self.kde.is_none() || (focused && !self.focused) {
            self.kde = Some((self.read)());
        }
        self.focused = focused;
        let dark = self
            .forced
            .unwrap_or_else(|| is_dark(self.kde.flatten(), ctx.system_theme()));
        WindowPalette::active(dark)
    }
}

/// Contraste WCAG entre duas cores opacas (1 a 21).
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let l = |c: Color32| 0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b());
    let (x, y) = (l(a), l(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Paleta do Estúdio a partir de um tema do menu: cores, raio, borda e sombra dura do `[window]`
/// do tema, para o Estúdio ter a cara de cada tema (a janela de configurações fica no Adesivo).
/// As fontes continuam as da janela (Inter e Rubik), que são as embutidas no egui.
pub fn from_theme(theme: &toolbox_core::Theme) -> WindowPalette {
    let c = |r: toolbox_core::Rgba| Color32::from_rgba_unmultiplied(r.r, r.g, r.b, r.a);
    let w = &theme.window;
    let lum = |r: toolbox_core::Rgba| {
        (0.2126 * r.r as f32 + 0.7152 * r.g as f32 + 0.0722 * r.b as f32) / 255.0
    };
    let dark = lum(w.background) < 0.5;
    let ink_on = |bg: toolbox_core::Rgba| {
        if lum(bg) < 0.55 {
            Color32::WHITE
        } else {
            rgb(0x111318)
        }
    };
    let mix = |a: Color32, b: Color32, t: f32| {
        let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
    };
    let shadow = w.shadow.is_visible().then(|| {
        let color = w.shadow.color.get(0).copied().unwrap_or(w.border);
        Shadow {
            offset: [w.shadow.x.round() as i8, w.shadow.y.round() as i8],
            blur: 0,
            spread: 0,
            color: c(color),
        }
    });
    let small = shadow.map(|s| Shadow {
        offset: [s.offset[0] / 2, s.offset[1] / 2],
        ..s
    });
    let field = c(w.field);
    let text = c(w.text);
    // O realce como traço ou texto só quando aparece sobre o fundo; senão, o texto.
    let highlight = c(w.highlight);
    let accent_ink = if contrast_ratio(highlight, c(w.background)) >= 3.0 {
        highlight
    } else {
        text
    };
    WindowPalette {
        font_body: ADESIVO.font_body,
        font_title: ADESIVO.font_title,
        radius: w.radius.clamp(0.0, 14.0),
        radius_card: (w.radius + 4.0).clamp(0.0, 20.0),
        border_width: w.border_width.clamp(1.0, 3.0),
        shadow,
        primary_border: c(w.border),
        primary_shadow: small,
        bg: c(w.background),
        panel: c(w.background),
        surface: field,
        surface_2: mix(field, text, 0.08),
        border: c(w.border),
        text,
        muted: c(w.dim),
        accent: highlight,
        accent_text: ink_on(w.highlight),
        accent_2: c(theme.palette.accent),
        accent_ink,
        danger: c(w.danger),
        danger_text: c(w.danger),
        dark,
    }
}

// Paletas só de teste: os widgets seguem a paleta do quadro, e os testes conferem o
// desenho também com fundo escuro e com outras cores.

#[cfg(test)]
pub const TOOLBOX: WindowPalette = WindowPalette {
    bg: rgb(0x07090d),
    panel: rgb(0x0e1116),
    surface: rgb(0x151b24),
    surface_2: rgb(0x1c2330),
    border: rgb(0x263040),
    text: rgb(0xe6edf3),
    muted: rgb(0x8b98a8),
    accent: rgb(0x4cc2ff),
    accent_text: rgb(0x06121a),
    accent_2: rgb(0x4cc2ff),
    accent_ink: rgb(0x4cc2ff),
    font_body: "Inter",
    font_title: "Inter",
    radius: 8.0,
    radius_card: 12.0,
    border_width: 1.0,
    shadow: None,
    danger: rgb(0xe5484d),
    danger_text: rgb(0xff8a8d),
    dark: true,
    primary_border: rgb(0x4cc2ff),
    primary_shadow: None,
};

#[cfg(test)]
pub const COMANDO: WindowPalette = WindowPalette {
    bg: rgb(0x060607),
    panel: rgb(0x0f0f11),
    surface: rgb(0x161618),
    surface_2: rgb(0x1f1f23),
    border: rgb(0x2a2a2e),
    text: rgb(0xededed),
    muted: rgb(0x9a9aa0),
    accent: rgb(0xff6363),
    accent_text: rgb(0xffffff),
    accent_2: rgb(0xff6363),
    accent_ink: rgb(0xff6363),
    primary_border: rgb(0xff6363),
    ..TOOLBOX
};

#[cfg(test)]
pub const NOTURNO: WindowPalette = WindowPalette {
    bg: rgb(0x050506),
    panel: rgb(0x0e0f10),
    surface: rgb(0x141516),
    surface_2: rgb(0x1c1d20),
    border: rgb(0x26282d),
    text: rgb(0xf7f8f8),
    muted: rgb(0x8a8f98),
    accent: rgb(0x5e6ad2),
    accent_text: rgb(0xffffff),
    accent_2: rgb(0x5e6ad2),
    accent_ink: rgb(0x5e6ad2),
    radius: 6.0,
    radius_card: 8.0,
    primary_border: rgb(0x5e6ad2),
    ..TOOLBOX
};

#[cfg(test)]
pub const JELLYKIT: WindowPalette = WindowPalette {
    bg: rgb(0xfbe9f2),
    panel: rgb(0xffffff),
    surface: rgb(0xfff4f9),
    surface_2: rgb(0xffe3f1),
    border: rgb(0xf0c6da),
    text: rgb(0x2a1830),
    muted: rgb(0x6f4560),
    accent: rgb(0xff8fc7),
    accent_text: rgb(0x2a1830),
    accent_2: rgb(0xff8fc7),
    accent_ink: rgb(0xff8fc7),
    font_body: "Inter",
    font_title: "Inter",
    radius: 14.0,
    radius_card: 20.0,
    border_width: 1.0,
    shadow: Some(Shadow {
        offset: [0, 10],
        blur: 30,
        spread: 0,
        color: Color32::from_rgba_unmultiplied_const(0xff, 0x8f, 0xc7, 51),
    }),
    danger: rgb(0xe5484d),
    danger_text: rgb(0xb4232a),
    dark: false,
    primary_border: rgb(0xff8fc7),
    primary_shadow: None,
};

#[cfg(test)]
pub const BEGE: WindowPalette = WindowPalette {
    bg: rgb(0xbfb7a3),
    panel: rgb(0xd9d2c0),
    surface: rgb(0xe9e3d3),
    surface_2: rgb(0xddd5c1),
    border: rgb(0x8a8170),
    text: rgb(0x2a2620),
    muted: rgb(0x575042),
    accent: rgb(0xf08a24),
    accent_text: rgb(0x2a2620),
    accent_2: rgb(0xf08a24),
    accent_ink: rgb(0xf08a24),
    font_body: "Inter",
    font_title: "Inter",
    radius: 2.0,
    radius_card: 3.0,
    border_width: 2.0,
    shadow: None,
    danger: rgb(0xe5484d),
    danger_text: rgb(0xb4232a),
    dark: false,
    primary_border: rgb(0xf08a24),
    primary_shadow: None,
};

thread_local! {
    /// `None` até o primeiro quadro, para os visuais do egui serem aplicados na primeira vez.
    static CURRENT: Cell<Option<WindowPalette>> = const { Cell::new(None) };
}

/// Paleta do quadro em desenho.
pub fn current() -> WindowPalette {
    CURRENT.with(Cell::get).unwrap_or(ADESIVO)
}

/// Troca a paleta da janela e, só quando ela muda, os visuais do egui (campos, menus,
/// seleção), nos dois temas do egui: a janela segue a paleta, não o claro/escuro do sistema.
pub fn set_current(ctx: &egui::Context, palette: WindowPalette) {
    if CURRENT.with(|c| c.replace(Some(palette))) != Some(palette) {
        let v = visuals(palette);
        ctx.set_visuals_of(egui::Theme::Dark, v.clone());
        ctx.set_visuals_of(egui::Theme::Light, v);
        ctx.all_styles_mut(|style| {
            for (kind, font) in &mut style.text_styles {
                if *kind == egui::TextStyle::Monospace {
                    continue;
                }
                font.family = egui::FontFamily::Name(if *kind == egui::TextStyle::Heading {
                    palette.font_title.into()
                } else {
                    palette.font_body.into()
                });
            }
        });
    }
}

/// Realce de passar o mouse: branco 6% (preto nos visuais claros, onde o branco some).
pub fn hover_overlay(p: &WindowPalette) -> Color32 {
    overlay(p, 15)
}

/// Realce da linha de configuração sob o ponteiro: branco (ou preto) 4%.
pub fn row_overlay(p: &WindowPalette) -> Color32 {
    overlay(p, 10)
}

/// Fundo da opção escolhida num trilho: branco (ou preto) 10%.
pub fn selected_overlay(p: &WindowPalette) -> Color32 {
    overlay(p, 26)
}

fn overlay(p: &WindowPalette, alpha: u8) -> Color32 {
    let ink = if p.dark { 255 } else { 0 };
    Color32::from_rgba_unmultiplied(ink, ink, ink, alpha)
}

/// Cartão do Adesivo: branco, borda azul-noite, canto de cartão e sombra dura sem desfoque.
/// Cartões, painéis, pop-ups e diálogos partem dele e só trocam a margem.
pub fn card_frame(p: &WindowPalette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(p.border_width, p.border))
        .corner_radius(p.radius_card)
        .shadow(p.shadow.unwrap_or(Shadow::NONE))
}

/// Linha das partes funcionais dos controles: borda do interruptor e do botão dele, trilho
/// ainda não percorrido do controle deslizante.
/// Na clara é a borda; na escura a borda quase preta some no painel (1,15:1), então vale o
/// cinza claro do texto secundário.
pub fn control_line(p: &WindowPalette) -> Color32 {
    if p.dark { p.muted } else { p.border }
}

/// Anel de foco do teclado: 3 px, mais grosso que qualquer borda, para não se confundir com ela.
pub fn focus_stroke(p: &WindowPalette) -> Stroke {
    Stroke::new(3.0, p.accent_ink)
}

/// Visuais do egui na paleta da janela.
pub fn visuals(p: WindowPalette) -> egui::Visuals {
    let mut v = if p.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.override_text_color = Some(p.text);
    // Controle desligado: 40% de opacidade.
    v.disabled_alpha = 0.4;
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(p.border_width, p.border);
    v.window_corner_radius = CornerRadius::same(p.radius_card as u8);
    v.window_shadow = p.shadow.unwrap_or(Shadow::NONE);
    v.extreme_bg_color = p.surface;
    v.faint_bg_color = p.surface;
    v.hyperlink_color = p.accent_ink;
    // O egui pinta os glifos selecionados com `selection.stroke`: texto do destaque sobre o
    // destaque. No escuro o âmbar vai inteiro; a 60% sobre o campo escuro ele escurece e o
    // texto sumiria.
    v.selection.bg_fill = if p.dark {
        p.accent
    } else {
        p.accent.gamma_multiply(0.6)
    };
    v.selection.stroke = Stroke::new(1.0, p.accent_text);
    for widget in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        widget.weak_bg_fill = p.surface;
        widget.bg_fill = p.surface;
        widget.bg_stroke = Stroke::new(1.0, p.border);
        widget.fg_stroke = Stroke::new(1.0, p.text);
        widget.corner_radius = CornerRadius::same(p.radius as u8);
    }
    v.widgets.hovered.weak_bg_fill = p.surface_2;
    v.widgets.hovered.bg_fill = p.surface_2;
    v.widgets.active.weak_bg_fill = p.surface_2;
    v.widgets.noninteractive.bg_fill = p.panel;
    v.widgets.noninteractive.weak_bg_fill = p.panel;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    v
}

/// Botão de um seletor segmentado (Simples | Avançado, intensidade, pacote): com a cor de
/// destaque quando escolhido.
pub fn segment(ui: &mut egui::Ui, label: &str, on: bool) -> egui::Response {
    let p = current();
    let text = egui::RichText::new(label).color(if on { p.accent_text } else { p.text });
    let response = ui.add(
        egui::Button::new(text)
            .fill(if on { p.accent } else { p.surface })
            .stroke(Stroke::new(1.0, if on { p.accent } else { p.border }))
            .corner_radius(CornerRadius::same(7)),
    );
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, on, label));
    response
}

/// Título pequeno de uma seção do formulário.
pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .small()
            .strong()
            .color(current().muted),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_palette_is_shared_by_the_frame() {
        let ctx = egui::Context::default();
        set_current(&ctx, JELLYKIT);
        assert_eq!(current(), JELLYKIT);
        assert!(!ctx.global_style().visuals.dark_mode);
        assert_eq!(ctx.global_style().visuals.panel_fill, JELLYKIT.panel);
        set_current(&ctx, COMANDO);
        assert_eq!(current(), COMANDO);
        assert!(ctx.global_style().visuals.dark_mode);
        set_current(&ctx, ADESIVO);
        assert_eq!(ctx.global_style().visuals.panel_fill, ADESIVO.panel);
    }

    #[test]
    fn palette_preserves_monospace() {
        let ctx = egui::Context::default();
        set_current(&ctx, ADESIVO);
        assert_eq!(
            ctx.global_style().text_styles[&egui::TextStyle::Monospace].family,
            egui::FontFamily::Monospace
        );
        assert_eq!(
            ctx.global_style().text_styles[&egui::TextStyle::Heading].family,
            egui::FontFamily::Name("Rubik".into())
        );
    }
}

#[cfg(test)]
mod adesivo_tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let linear = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn adesivo_light_values() {
        assert_eq!(WindowPalette::active(false), ADESIVO);
        assert_eq!(current(), ADESIVO);
        assert_eq!(ADESIVO.panel, Color32::from_rgb(0xf6, 0xf1, 0xe7));
        assert_eq!(ADESIVO.surface, Color32::WHITE);
        assert_eq!(ADESIVO.text, Color32::from_rgb(0x17, 0x1b, 0x2e));
        assert_eq!(ADESIVO.border, ADESIVO.text);
        assert_eq!(ADESIVO.accent, Color32::from_rgb(0xf2, 0xa9, 0x3b));
        assert_eq!(ADESIVO.accent_2, Color32::from_rgb(0x2b, 0xb3, 0xa3));
        assert_eq!(ADESIVO.muted, Color32::from_rgb(0x4a, 0x51, 0x63));
        assert_eq!(ADESIVO.border_width, 2.5);
        assert_eq!((ADESIVO.radius, ADESIVO.radius_card), (12.0, 16.0));
        assert_eq!((ADESIVO.font_title, ADESIVO.font_body), ("Rubik", "Inter"));
        const { assert!(!ADESIVO.dark) };
    }

    #[test]
    fn adesivo_dark_values_from_the_mockup() {
        let p = ADESIVO_ESCURO;
        assert_eq!(WindowPalette::active(true), p);
        assert_eq!((p.bg, p.panel), (rgb(0x171a23), rgb(0x171a23)));
        assert_eq!((p.surface, p.surface_2), (rgb(0x222736), rgb(0x2f3547)));
        assert_eq!(p.border, rgb(0x07080c));
        assert_eq!((p.text, p.muted), (rgb(0xf3ecdf), rgb(0xaeb5c7)));
        assert_eq!((p.accent, p.accent_text), (rgb(0xf2a93b), rgb(0x1b2033)));
        assert_eq!(p.accent_2, rgb(0x2bb3a3));
        assert_eq!(p.shadow.unwrap().color, rgb(0x07080c));
        assert_eq!(p.primary_shadow.unwrap().color, rgb(0x07080c));
        // Mesma forma da clara: só as cores mudam.
        assert_eq!(
            (
                p.radius,
                p.radius_card,
                p.border_width,
                p.font_title,
                p.font_body
            ),
            (12.0, 16.0, 2.5, "Rubik", "Inter")
        );
        const { assert!(ADESIVO_ESCURO.dark) };
    }

    #[test]
    fn adesivo_text_is_readable() {
        for p in [ADESIVO, ADESIVO_ESCURO] {
            for (ink, fill) in [
                (p.text, p.panel),
                (p.text, p.surface),
                (p.text, p.surface_2),
                (p.muted, p.panel),
                (p.muted, p.surface),
                (p.accent_text, p.accent),
                (p.accent_text, p.accent_2),
                (p.danger_text, p.panel),
                (p.danger_text, p.surface),
            ] {
                assert!(contrast(ink, fill) >= 4.5, "{ink:?} {fill:?}");
            }
        }
    }

    #[test]
    fn focus_ring_and_ink_are_visible_on_cream_and_white() {
        for p in [ADESIVO, ADESIVO_ESCURO] {
            for fill in [p.panel, p.surface, p.surface_2] {
                assert!(contrast(focus_stroke(&p).color, fill) >= 3.0, "{fill:?}");
                assert!(contrast(p.accent_ink, fill) >= 4.5, "{fill:?}");
                assert!(
                    contrast(visuals(p).hyperlink_color, fill) >= 4.5,
                    "{fill:?}"
                );
            }
        }
        // Na clara, o âmbar não passa como texto: só como fundo, com texto azul-noite.
        assert!(contrast(ADESIVO.accent, ADESIVO.panel) < 3.0);
    }

    /// `fill` (pré-multiplicado, como o egui guarda) pintado sobre `under`, em gama.
    fn over(fill: Color32, under: Color32) -> Color32 {
        let keep = 1.0 - f32::from(fill.a()) / 255.0;
        let mix = |f: u8, u: u8| (f32::from(f) + f32::from(u) * keep).round().min(255.0) as u8;
        Color32::from_rgb(
            mix(fill.r(), under.r()),
            mix(fill.g(), under.g()),
            mix(fill.b(), under.b()),
        )
    }

    #[test]
    fn selected_text_is_readable_on_its_highlight() {
        // O egui pinta os glifos selecionados com `selection.stroke.color` sobre
        // `selection.bg_fill`, que cai sobre o campo (superfície) ou o painel.
        for p in [ADESIVO, ADESIVO_ESCURO] {
            let v = visuals(p);
            for under in [p.surface, p.panel, p.surface_2] {
                let highlight = over(v.selection.bg_fill, under);
                let ratio = contrast(v.selection.stroke.color, highlight);
                assert!(ratio >= 4.5, "{}: {ratio:.2} sobre {under:?}", p.dark);
            }
        }
    }

    #[test]
    fn control_lines_stand_out_from_the_panel() {
        // Borda do interruptor (trilho e botão), trilho desligado e o trilho ainda não
        // percorrido do controle deslizante: partes funcionais, ≥ 3:1.
        for p in [ADESIVO, ADESIVO_ESCURO] {
            let line = control_line(&p);
            for fill in [p.panel, p.surface, p.surface_2] {
                let ratio = contrast(line, fill);
                assert!(ratio >= 3.0, "{}: {ratio:.2} sobre {fill:?}", p.dark);
            }
        }
        assert_eq!(control_line(&ADESIVO), ADESIVO.border);
    }

    #[test]
    fn scheme_order_is_kde_then_system_then_light() {
        use egui::Theme;
        assert!(is_dark(Some(true), Some(Theme::Light)));
        assert!(!is_dark(Some(false), Some(Theme::Dark)));
        assert!(is_dark(None, Some(Theme::Dark)));
        assert!(!is_dark(None, Some(Theme::Light)));
        assert!(!is_dark(None, None));
    }

    #[test]
    fn scheme_watch_reads_on_open_and_on_focus_gain_only() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static READS: AtomicUsize = AtomicUsize::new(0);
        static DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
        fn read() -> Option<bool> {
            READS.fetch_add(1, Ordering::SeqCst);
            Some(DARK.load(Ordering::SeqCst))
        }
        let ctx = egui::Context::default();
        let mut watch = SchemeWatch::with_reader(read);
        let mut frame = |focused: bool| {
            let input = egui::RawInput {
                focused,
                ..Default::default()
            };
            let mut palette = None;
            ctx.run_ui(input, |ui| palette = Some(watch.palette(ui.ctx())))
                .textures_delta
                .clear();
            palette.unwrap()
        };
        // Ao abrir: uma leitura.
        assert_eq!(frame(true), ADESIVO_ESCURO);
        assert_eq!(READS.load(Ordering::SeqCst), 1);
        // Quadros seguidos com foco: nenhuma leitura nova (sem polling).
        DARK.store(false, Ordering::SeqCst);
        for _ in 0..5 {
            assert_eq!(frame(true), ADESIVO_ESCURO);
        }
        assert_eq!(READS.load(Ordering::SeqCst), 1);
        // Perde o foco e ganha de novo: relê e troca a paleta.
        assert_eq!(frame(false), ADESIVO_ESCURO);
        assert_eq!(READS.load(Ordering::SeqCst), 1);
        assert_eq!(frame(true), ADESIVO);
        assert_eq!(READS.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn scheme_watch_force_wins_and_tests_never_read_the_real_kdeglobals() {
        let ctx = egui::Context::default();
        let mut watch = SchemeWatch::system();
        let mut palette = None;
        let frame = |watch: &mut SchemeWatch, palette: &mut Option<WindowPalette>| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                *palette = Some(watch.palette(ui.ctx()))
            })
            .textures_delta
            .clear();
        };
        frame(&mut watch, &mut palette);
        // Nos testes, o leitor do sistema não abre arquivo nenhum: sem KDE e sem tema do
        // sistema, vale a clara.
        assert_eq!(palette, Some(ADESIVO));
        watch.force(Some(true));
        frame(&mut watch, &mut palette);
        assert_eq!(palette, Some(ADESIVO_ESCURO));
    }

    #[test]
    fn hard_shadows_have_no_blur() {
        let dark = ADESIVO_ESCURO.shadow.unwrap();
        assert_eq!((dark.offset, dark.blur), ([5, 5], 0));
        let card = ADESIVO.shadow.unwrap();
        assert_eq!(
            (card.offset, card.blur, card.color),
            ([5, 5], 0, ADESIVO.text)
        );
        let button = ADESIVO.primary_shadow.unwrap();
        assert_eq!((button.offset, button.blur), ([3, 3], 0));
    }
}
