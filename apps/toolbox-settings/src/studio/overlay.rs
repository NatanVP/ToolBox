//! Janela única sobreposta do Estúdio, divisórias, botões com estados e cartão em foco.

use eframe::egui;

use crate::window_style::WindowPalette;

pub(crate) const VEIL_ALPHA: f32 = 0.68;
pub(crate) const OPEN_MS: u64 = 140;
pub(crate) const RECIPES_COLOR: egui::Color32 = egui::Color32::from_rgb(253, 186, 116);
const DISABLED_ALPHA: f32 = 0.40;

/// Superfícies, linhas e tintas derivadas da paleta ativa (escuro da prancha AcabB ou claro).
#[derive(Clone, Copy)]
pub(crate) struct SurfaceColors {
    pub(crate) window_bg: egui::Color32,
    pub(crate) panel_bg: egui::Color32,
    pub(crate) focus_card_bg: egui::Color32,
    pub(crate) preview_bg: egui::Color32,
    pub(crate) surface_subtle: egui::Color32,
    pub(crate) surface_2: egui::Color32,
    pub(crate) hover_bg: egui::Color32,
    pub(crate) hairline: egui::Color32,
    pub(crate) border: egui::Color32,
    pub(crate) text: egui::Color32,
    pub(crate) text_soft: egui::Color32,
    pub(crate) muted: egui::Color32,
    pub(crate) keycap_bg: egui::Color32,
    pub(crate) keycap_border: egui::Color32,
    pub(crate) success: egui::Color32,
    pub(crate) dark: bool,
}

/// Resolve as cores da janela única para a paleta informada.
pub(crate) fn colors(p: WindowPalette) -> SurfaceColors {
    // Tudo sai da paleta (o tema do menu no Estúdio): só o realce do hover e as linhas finas
    // mudam de branco para preto conforme o fundo.
    let (hover, subtle, keycap) = if p.dark {
        (
            egui::Color32::from_white_alpha(15),
            egui::Color32::from_white_alpha(8),
            egui::Color32::from_white_alpha(10),
        )
    } else {
        (egui::Color32::from_black_alpha(15), p.surface, p.surface_2)
    };
    SurfaceColors {
        window_bg: p.panel,
        panel_bg: p.panel,
        focus_card_bg: p.surface,
        preview_bg: p.bg,
        surface_subtle: subtle,
        surface_2: p.surface_2,
        hover_bg: hover,
        hairline: p.border,
        border: p.border,
        text: p.text,
        text_soft: p.text,
        muted: p.muted,
        keycap_bg: keycap,
        keycap_border: p.border,
        success: if p.dark {
            egui::Color32::from_rgb(74, 222, 128)
        } else {
            egui::Color32::from_rgb(0x1a, 0x7f, 0x37)
        },
        dark: p.dark,
    }
}

/// Cor de categoria legível na paleta: os tons pastel valem nos temas escuros; nos claros
/// escurecem na direção do texto até passar de 3:1 sobre o fundo.
pub(crate) fn tint_for(color: egui::Color32, p: WindowPalette) -> egui::Color32 {
    let mut t = 0.0_f32;
    let mut out = color;
    while crate::window_style::contrast_ratio(out, p.panel) < 3.0 && t < 1.0 {
        t += 0.1;
        let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        out = egui::Color32::from_rgb(
            l(color.r(), p.text.r()),
            l(color.g(), p.text.g()),
            l(color.b(), p.text.b()),
        );
    }
    out
}

pub(crate) fn current_colors() -> SurfaceColors {
    colors(crate::window_style::current())
}

/// Abertura finita; movimento reduzido mostra o estado final desde o primeiro quadro.
pub(crate) fn open_progress(elapsed_ms: u64, reduced: bool) -> f32 {
    if reduced {
        1.0
    } else {
        elapsed_ms.min(OPEN_MS) as f32 / OPEN_MS as f32
    }
}

/// Escala a janela em torno do centro da tela durante a abertura, incluindo a entrada do mouse.
pub(crate) fn card_transform(center: egui::Pos2, progress: f32) -> egui::emath::TSTransform {
    let scale = 0.96 + 0.04 * progress;
    egui::emath::TSTransform::from_translation(center.to_vec2())
        * egui::emath::TSTransform::from_scaling(scale)
        * egui::emath::TSTransform::from_translation(-center.to_vec2())
}

/// Escurece o desktop sem apagar a transparência do viewport.
pub(crate) fn veil(ui: &mut egui::Ui, alpha: f32) {
    ui.painter().rect_filled(
        ui.max_rect(),
        0.0,
        egui::Color32::from_black_alpha((alpha.clamp(0.0, 1.0) * 255.0).round() as u8),
    );
}

/// Linha fina horizontal entre seções da janela única.
pub(crate) fn divider_h(painter: &egui::Painter, x: egui::Rangef, y: f32) {
    painter.hline(x, y, egui::Stroke::new(1.0, current_colors().hairline));
}

/// Linha fina vertical entre colunas da janela única.
pub(crate) fn divider_v(painter: &egui::Painter, x: f32, y: egui::Rangef) {
    painter.vline(x, y, egui::Stroke::new(1.0, current_colors().hairline));
}

/// Anel de foco de 2 px na cor de destaque ao redor de um controle clicável.
pub(crate) fn focus_ring(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    accent: egui::Color32,
) {
    painter.rect_stroke(
        rect.expand(1.0),
        radius + 1.0,
        egui::Stroke::new(2.0, accent),
        egui::StrokeKind::Outside,
    );
}

/// Janela única arredondada da prancha AcabB, seguindo a paleta do tema ativo.
pub(crate) fn window_panel<R>(
    ctx: &egui::Context,
    layout: &super::ring::Layout,
    progress: f32,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let id = egui::Id::unique("studio-window");
    if progress < 1.0 {
        ctx.set_transform_layer(
            egui::LayerId::new(egui::Order::Middle, id),
            card_transform(ctx.content_rect().center(), progress),
        );
    }
    let c = current_colors();
    let scale = layout.scale;
    let radius = (18.0 * scale).round().clamp(1.0, 255.0) as u8;
    let shadow = egui::Shadow {
        offset: [0, (40.0 * scale).round().clamp(0.0, 127.0) as i8],
        blur: (120.0 * scale).round().clamp(0.0, 255.0) as u8,
        spread: 0,
        color: egui::Color32::from_black_alpha(if c.dark { 179 } else { 96 }),
    };
    egui::Area::new(id)
        .fade_in(false)
        .fixed_pos(layout.window.min)
        .constrain(false)
        .movable(false)
        .show(ctx, |ui| {
            ui.multiply_opacity(progress);
            ui.set_min_size(layout.window.size());
            ui.set_max_size(layout.window.size());
            egui::Frame::new()
                .fill(c.window_bg)
                .stroke(egui::Stroke::new(1.0, c.border))
                .corner_radius(radius)
                .shadow(shadow)
                .show(ui, |ui| {
                    let inner = layout.window.shrink(1.0);
                    ui.set_min_size(inner.size());
                    ui.set_max_size(inner.size());
                    let painter = ui.painter();
                    let x_range = layout.window.x_range();
                    divider_h(painter, x_range, layout.top.bottom());
                    divider_h(painter, x_range, layout.bottom.top());
                    let cols_y = egui::Rangef::new(layout.top.bottom(), layout.bottom.top());
                    for x in layout.dividers_x {
                        divider_v(painter, x, cols_y);
                    }
                    content(ui)
                })
                .inner
        })
}

/// Cabeçalho padrão das colunas (36 px escalados): título à esquerda, info à direita e linha fina.
pub(crate) fn column_header(ui: &mut egui::Ui, scale: f32, title: &str, info: &str) {
    let c = current_colors();
    let height = 36.0 * scale;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let inner = rect.shrink2(egui::vec2(10.0 * scale, 0.0));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.label(
        egui::RichText::new(title)
            .size(14.0 * scale)
            .strong()
            .color(c.text),
    );
    row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add(
            egui::Label::new(egui::RichText::new(info).size(12.0 * scale).color(c.muted))
                .truncate()
                .selectable(false),
        );
    });
    divider_h(ui.painter(), rect.x_range(), rect.bottom());
}

/// Contorno tracejado com cantos arredondados para espaços vazios e próximo passo.
pub(crate) fn dashed_rect(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    color: egui::Color32,
) {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let mut points = Vec::with_capacity(25);
    let corners = [
        (
            egui::pos2(rect.right() - r, rect.top() + r),
            -std::f32::consts::FRAC_PI_2,
            0.0,
        ),
        (
            egui::pos2(rect.right() - r, rect.bottom() - r),
            0.0,
            std::f32::consts::FRAC_PI_2,
        ),
        (
            egui::pos2(rect.left() + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            egui::pos2(rect.left() + r, rect.top() + r),
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ),
    ];
    for (center, start, end) in corners {
        for step in 0..=4 {
            let t = step as f32 / 4.0;
            let angle = start + (end - start) * t;
            points.push(center + egui::vec2(angle.cos() * r, angle.sin() * r));
        }
    }
    if let Some(&first) = points.first() {
        points.push(first);
    }
    painter.extend(egui::Shape::dashed_line(
        &points,
        egui::Stroke::new(1.0, color),
        4.0,
        4.0,
    ));
}

/// Máscara de degradê vertical usada nas extremidades da roda do seletor.
pub(crate) fn vertical_fade(
    painter: &egui::Painter,
    rect: egui::Rect,
    bg: egui::Color32,
    top_to_bottom: bool,
) {
    let clear = egui::Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 0);
    let (top, bottom) = if top_to_bottom {
        (bg, clear)
    } else {
        (clear, bg)
    };
    let mut mesh = egui::Mesh::default();
    let uv = egui::epaint::WHITE_UV;
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.left_top(),
        uv,
        color: top,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.right_top(),
        uv,
        color: top,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.right_bottom(),
        uv,
        color: bottom,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.left_bottom(),
        uv,
        color: bottom,
    });
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Tecla discreta como widget (usada na barra de busca e nas dicas do rodapé).
pub(crate) fn keycap(ui: &mut egui::Ui, text: &str) {
    let c = current_colors();
    egui::Frame::new()
        .fill(c.keycap_bg)
        .stroke(egui::Stroke::new(1.0, c.keycap_border))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .monospace()
                        .size(10.0)
                        .color(c.muted),
                )
                .selectable(false),
            );
        });
}

fn keycap_galley(
    painter: &egui::Painter,
    text: &str,
    color: egui::Color32,
) -> std::sync::Arc<egui::Galley> {
    painter.layout_no_wrap(text.to_owned(), egui::FontId::monospace(10.0), color)
}

fn paint_keycap(
    painter: &egui::Painter,
    rect: egui::Rect,
    galley: std::sync::Arc<egui::Galley>,
    bg: egui::Color32,
    border: egui::Color32,
) {
    painter.rect(
        rect,
        4.0,
        bg,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let pos = rect.center() - galley.size() * 0.5;
    painter.galley(pos, galley, egui::Color32::TRANSPARENT);
}

/// Desenha um ícone simples de lupa sem depender de fonte emoji.
pub(crate) fn paint_search_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    color: egui::Color32,
) {
    let r = size * 0.30;
    let lens = center - egui::vec2(size * 0.08, size * 0.08);
    let stroke = egui::Stroke::new(1.4, color);
    painter.circle_stroke(lens, r, stroke);
    let handle_start = lens + egui::vec2(r * 0.72, r * 0.72);
    let handle_end = center + egui::vec2(size * 0.36, size * 0.36);
    painter.line_segment([handle_start, handle_end], stroke);
}

/// Desenha um ícone simples de lixeira sem depender de fonte emoji.
pub(crate) fn paint_trash_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(1.3, color);
    let w = size * 0.56;
    let h = size * 0.62;
    let top_y = center.y - h * 0.32;
    let bot_y = center.y + h * 0.45;
    // Tampa e alça.
    painter.line_segment(
        [
            egui::pos2(center.x - w * 0.60, top_y),
            egui::pos2(center.x + w * 0.60, top_y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(center.x - w * 0.22, top_y - h * 0.16),
            egui::pos2(center.x + w * 0.22, top_y - h * 0.16),
        ],
        stroke,
    );
    // Corpo.
    let body = egui::Rect::from_min_max(
        egui::pos2(center.x - w * 0.44, top_y),
        egui::pos2(center.x + w * 0.44, bot_y),
    );
    painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
    // Linhas internas.
    for dx in [-w * 0.15, w * 0.15] {
        painter.line_segment(
            [
                egui::pos2(center.x + dx, top_y + h * 0.18),
                egui::pos2(center.x + dx, bot_y - h * 0.16),
            ],
            stroke,
        );
    }
}

#[derive(Clone, Copy)]
enum ButtonKind {
    Ghost { pressed: bool },
    Secondary,
    Primary,
}

struct ButtonSpec<'a> {
    kind: ButtonKind,
    label: &'a str,
    icon: Option<&'a str>,
    key: Option<&'a str>,
    full_width: bool,
}

/// Implementação compartilhada dos botões fantasma, secundário e primário do Estúdio.
fn styled_button(ui: &mut egui::Ui, spec: ButtonSpec<'_>) -> egui::Response {
    let p = crate::window_style::current();
    let c = colors(p);
    let enabled = ui.is_enabled();
    let alpha = if enabled { 1.0 } else { DISABLED_ALPHA };
    let painter = ui.painter();

    let (text_color, key_color, pad_x, gap, height) = match spec.kind {
        ButtonKind::Ghost { pressed } => (
            if pressed { c.text } else { c.text_soft }.gamma_multiply(alpha),
            if pressed { p.accent_ink } else { c.muted }.gamma_multiply(alpha),
            8.0,
            5.0,
            30.0,
        ),
        ButtonKind::Secondary => (
            c.text.gamma_multiply(alpha),
            c.muted.gamma_multiply(alpha),
            12.0,
            8.0,
            32.0,
        ),
        ButtonKind::Primary => (
            p.accent_text.gamma_multiply(alpha),
            p.accent_text.gamma_multiply(0.85 * alpha),
            12.0,
            8.0,
            32.0,
        ),
    };

    let mut font_size = match spec.kind {
        ButtonKind::Ghost { .. } => 12.0,
        ButtonKind::Secondary | ButtonKind::Primary => 12.5,
    };
    let key_galley = spec.key.map(|k| keycap_galley(painter, k, key_color));
    let key_extra = key_galley
        .as_ref()
        .map_or(0.0, |kg| kg.size().x + 8.0 + gap);

    if spec.full_width {
        let avail = ui.available_width();
        let probe = painter.layout_no_wrap(
            spec.label.to_owned(),
            egui::FontId::proportional(font_size),
            text_color,
        );
        if probe.size().x + key_extra + pad_x * 2.0 > avail {
            font_size = 11.0;
        }
    }

    let label_galley = painter.layout_no_wrap(
        spec.label.to_owned(),
        egui::FontId::proportional(font_size),
        text_color,
    );
    let icon_galley = spec.icon.map(|ic| {
        painter.layout_no_wrap(
            ic.to_owned(),
            egui::FontId::proportional(font_size),
            text_color,
        )
    });

    let icon_extra = icon_galley.as_ref().map_or(0.0, |ic| ic.size().x + gap);
    let content_w = icon_extra + label_galley.size().x + key_extra;
    let width = if spec.full_width {
        ui.available_width().max(60.0)
    } else {
        content_w + pad_x * 2.0
    };

    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }

    let painter = ui.painter();
    match spec.kind {
        ButtonKind::Ghost { pressed } => {
            let fill = if pressed {
                p.accent.gamma_multiply(0.16 * alpha)
            } else if response.hovered() && enabled {
                c.hover_bg
            } else {
                egui::Color32::TRANSPARENT
            };
            let stroke = if pressed {
                egui::Stroke::new(1.0, p.accent_ink.gamma_multiply(0.40 * alpha))
            } else {
                egui::Stroke::NONE
            };
            painter.rect(rect, 8.0, fill, stroke, egui::StrokeKind::Inside);
        }
        ButtonKind::Secondary => {
            let fill = if response.hovered() && enabled {
                c.surface_2
            } else {
                c.surface_subtle.gamma_multiply(alpha)
            };
            painter.rect(
                rect,
                8.0,
                fill,
                egui::Stroke::new(1.0, c.border.gamma_multiply(alpha)),
                egui::StrokeKind::Inside,
            );
        }
        ButtonKind::Primary => {
            painter.rect_filled(rect, 8.0, p.accent.gamma_multiply(alpha));
            if response.hovered() && enabled {
                painter.rect_filled(rect, 8.0, c.hover_bg);
            }
        }
    }
    if response.has_focus() && enabled {
        focus_ring(painter, rect, 8.0, p.accent_ink);
    }

    let cy = rect.center().y;
    let mut x = if spec.full_width {
        (rect.center().x - content_w * 0.5).max(rect.left() + 8.0)
    } else {
        rect.left() + pad_x
    };
    if let Some(ic) = icon_galley {
        let w = ic.size().x;
        let h = ic.size().y;
        painter.galley(egui::pos2(x, cy - h * 0.5), ic, egui::Color32::TRANSPARENT);
        x += w + gap;
    }
    let lw = label_galley.size().x;
    let lh = label_galley.size().y;
    painter.galley(
        egui::pos2(x, cy - lh * 0.5),
        label_galley,
        egui::Color32::TRANSPARENT,
    );
    if let Some(kg) = key_galley {
        let kw = kg.size().x + 8.0;
        let kh = kg.size().y + 4.0;
        let kx = (x + lw + gap).min(rect.right() - kw - 6.0);
        let krect = egui::Rect::from_min_size(egui::pos2(kx, cy - kh * 0.5), egui::vec2(kw, kh));
        let (kbg, kborder) = match spec.kind {
            ButtonKind::Ghost { pressed: true } => (
                c.keycap_bg.gamma_multiply(alpha),
                p.accent_ink.gamma_multiply(0.40 * alpha),
            ),
            ButtonKind::Primary => (
                p.accent_text.gamma_multiply(0.14 * alpha),
                p.accent_text.gamma_multiply(0.35 * alpha),
            ),
            ButtonKind::Ghost { pressed: false } | ButtonKind::Secondary => (
                c.keycap_bg.gamma_multiply(alpha),
                c.keycap_border.gamma_multiply(alpha),
            ),
        };
        paint_keycap(painter, krect, kg, kbg, kborder);
    }

    match spec.kind {
        ButtonKind::Ghost { pressed } => response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, pressed, spec.label)
        }),
        ButtonKind::Secondary | ButtonKind::Primary => response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, spec.label)),
    }
    response
}

/// Botão fantasma com ícone e tecla opcionais; quando `pressed`, mostra o realce de alternância.
pub(crate) fn ghost_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Option<&str>,
    key: Option<&str>,
    pressed: bool,
) -> egui::Response {
    styled_button(
        ui,
        ButtonSpec {
            kind: ButtonKind::Ghost { pressed },
            label,
            icon,
            key,
            full_width: false,
        },
    )
}

/// Botão secundário (fundo translúcido, borda sutil e tecla opcional).
pub(crate) fn secondary_button(
    ui: &mut egui::Ui,
    label: &str,
    key: Option<&str>,
) -> egui::Response {
    styled_button(
        ui,
        ButtonSpec {
            kind: ButtonKind::Secondary,
            label,
            icon: None,
            key,
            full_width: false,
        },
    )
}

/// Botão primário preenchido na cor de destaque, com tecla opcional e largura total opcional.
pub(crate) fn primary_button(
    ui: &mut egui::Ui,
    label: &str,
    key: Option<&str>,
    full_width: bool,
) -> egui::Response {
    styled_button(
        ui,
        ButtonSpec {
            kind: ButtonKind::Primary,
            label,
            icon: None,
            key,
            full_width,
        },
    )
}

pub(crate) fn picker_label(ui: &mut egui::Ui, rect: egui::Rect, text: egui::RichText) {
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    )
    .add(egui::Label::new(text).truncate().selectable(false));
}

fn picker_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    icon: &str,
    size: f32,
    fill: egui::Color32,
    text: egui::Color32,
) {
    painter.circle_filled(center, radius, fill);
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(size),
        text,
    );
}

pub(crate) fn picker_row(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    scale: f32,
    (icon, name): (&str, &str),
    color: egui::Color32,
    alpha: f32,
    hovered: bool,
) {
    let c = current_colors();
    if hovered {
        ui.painter().rect_filled(rect, 8.0 * scale, c.hover_bg);
    }
    let center = rect.left_center() + egui::vec2(20.0 * scale, 0.0);
    let icon_ink = if c.dark { color } else { c.text };
    picker_icon(
        ui.painter(),
        center,
        11.0 * scale,
        icon,
        11.0 * scale,
        color.gamma_multiply(alpha * 0.22),
        icon_ink.gamma_multiply(alpha),
    );
    let label = egui::Rect::from_min_max(
        rect.min + egui::vec2(38.0 * scale, 0.0),
        rect.max - egui::vec2(8.0 * scale, 0.0),
    );
    picker_label(
        ui,
        label,
        egui::RichText::new(name)
            .color(c.text.gamma_multiply(alpha))
            .size(13.0 * scale),
    );
}

/// Rótulo com quebra limitada, inclusive em palavras e números sem espaços.
fn picker_excerpt(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: String,
    font: egui::FontId,
    color: egui::Color32,
    max_rows: usize,
) {
    let mut job = egui::text::LayoutJob::simple(text, font, color, rect.width().max(20.0));
    job.wrap.max_rows = max_rows;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    )
    .add(
        egui::Label::new(galley)
            .selectable(false)
            .show_tooltip_when_elided(false),
    );
}

/// Cartão em foco da roda do seletor (prancha AcabB), respeitando temas escuros e claros.
/// Devolve a resposta do botão primário de encaixar no rodapé do cartão.
pub(crate) fn picker_card(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    scale: f32,
    cat_color: egui::Color32,
    (icon, name, description): (&str, &str, &str),
    preview: Option<&super::picker::Preview>,
    footer_text: String,
) -> egui::Response {
    use super::picker::Preview;
    let p = crate::window_style::current();
    let c = colors(p);
    let pad = 12.0 * scale;
    let inner_w = (rect.width() - pad * 2.0).max(40.0);
    let at = |x: f32, y: f32, w: f32, h: f32| {
        egui::Rect::from_min_size(rect.min + egui::vec2(x, y), egui::vec2(w, h))
    };

    let radius = 10.0 * scale;
    let shadow = egui::Shadow {
        offset: [0, (8.0 * scale).round().clamp(0.0, 127.0) as i8],
        blur: (24.0 * scale).round().clamp(0.0, 255.0) as u8,
        spread: 0,
        color: egui::Color32::from_black_alpha(if c.dark { 120 } else { 48 }),
    };
    ui.painter()
        .add(shadow.as_shape(rect, radius.round().clamp(1.0, 255.0) as u8));
    ui.painter().rect(
        rect,
        radius,
        c.focus_card_bg,
        egui::Stroke::new(
            1.0,
            if c.dark {
                cat_color.gamma_multiply(0.53)
            } else {
                p.accent_ink.gamma_multiply(0.65)
            },
        ),
        egui::StrokeKind::Inside,
    );

    // Ícone num círculo de 30 px na cor da categoria a 15%.
    let icon_diam = 30.0 * scale;
    let icon_rect = at(pad, pad, icon_diam, icon_diam);
    picker_icon(
        ui.painter(),
        icon_rect.center(),
        icon_diam * 0.5,
        icon,
        14.0 * scale,
        cat_color.gamma_multiply(if c.dark { 0.15 } else { 0.30 }),
        if c.dark { cat_color } else { c.text },
    );

    let text_x = pad + icon_diam + 10.0 * scale;
    let text_w = (rect.width() - text_x - pad).max(20.0);
    let title_family = egui::FontFamily::Name("Jost".into());
    let mut title = egui::RichText::new(name)
        .color(c.text)
        .size(15.0 * scale)
        .strong();
    if ui.fonts(|fonts| fonts.definitions().families.contains_key(&title_family)) {
        title = title.family(title_family);
    }
    picker_label(
        ui,
        at(text_x, pad - 1.0 * scale, text_w, 20.0 * scale),
        title,
    );
    picker_excerpt(
        ui,
        at(text_x, pad + 19.0 * scale, text_w, 30.0 * scale),
        description.into(),
        egui::FontId::proportional(12.0 * scale),
        c.muted,
        2,
    );

    // Caixa de prévia: altura reservada inclusive durante o giro, para não piscar.
    let preview_top = pad + 54.0 * scale;
    let button_h = 32.0;
    let preview_bottom =
        (rect.height() - pad - button_h - 8.0 * scale).max(preview_top + 48.0 * scale);
    let preview_rect = at(pad, preview_top, inner_w, preview_bottom - preview_top);
    ui.painter().rect(
        preview_rect,
        6.0 * scale,
        c.preview_bg,
        egui::Stroke::new(1.0, c.hairline),
        egui::StrokeKind::Inside,
    );

    let box_pad = 8.0 * scale;
    let box_inner = preview_rect.shrink(box_pad);
    if let Some(preview) = preview {
        match preview {
            Preview::Text { before, after } if before == after => {
                picker_label(
                    ui,
                    box_inner,
                    egui::RichText::new("Sem alteração")
                        .size(12.0 * scale)
                        .color(c.muted),
                );
            }
            Preview::Text { before, after } => {
                let half_h = (box_inner.height() - 5.0 * scale).max(24.0 * scale) * 0.5;
                let lbl_h = 12.0 * scale;
                let val_h = (half_h - lbl_h).max(12.0 * scale);

                let before_lbl =
                    egui::Rect::from_min_size(box_inner.min, egui::vec2(box_inner.width(), lbl_h));
                let before_val = egui::Rect::from_min_size(
                    box_inner.min + egui::vec2(0.0, lbl_h),
                    egui::vec2(box_inner.width(), val_h),
                );
                picker_label(
                    ui,
                    before_lbl,
                    egui::RichText::new("ANTES")
                        .size(10.0 * scale)
                        .extra_letter_spacing(1.2)
                        .color(c.muted),
                );
                picker_excerpt(
                    ui,
                    before_val,
                    before.clone(),
                    egui::FontId::monospace(11.0 * scale),
                    c.muted,
                    1,
                );

                let mid_y = box_inner.top() + half_h + 2.0 * scale;
                divider_h(ui.painter(), box_inner.x_range(), mid_y);

                let after_top = mid_y + 3.0 * scale;
                let after_lbl = egui::Rect::from_min_size(
                    egui::pos2(box_inner.left(), after_top),
                    egui::vec2(box_inner.width(), lbl_h),
                );
                let after_val = egui::Rect::from_min_size(
                    egui::pos2(box_inner.left(), after_top + lbl_h),
                    egui::vec2(box_inner.width(), val_h),
                );
                picker_label(
                    ui,
                    after_lbl,
                    egui::RichText::new("DEPOIS")
                        .size(10.0 * scale)
                        .extra_letter_spacing(1.2)
                        .color(if c.dark { cat_color } else { p.accent_ink }),
                );
                picker_excerpt(
                    ui,
                    after_val,
                    after.clone(),
                    egui::FontId::monospace(11.0 * scale),
                    c.text,
                    1,
                );
            }
            Preview::Empty => {
                picker_excerpt(
                    ui,
                    box_inner,
                    "Cole um texto na Entrada para ver a prévia".into(),
                    egui::FontId::proportional(11.5 * scale),
                    c.muted,
                    2,
                );
            }
            Preview::Big => {
                picker_excerpt(
                    ui,
                    box_inner,
                    "Texto grande: a prévia aparece ao encaixar".into(),
                    egui::FontId::proportional(11.5 * scale),
                    c.muted,
                    2,
                );
            }
            Preview::Manual => {
                picker_excerpt(
                    ui,
                    box_inner,
                    "Este passo não roda sozinho.".into(),
                    egui::FontId::proportional(11.5 * scale),
                    c.muted,
                    2,
                );
            }
            Preview::Error(message) => {
                picker_excerpt(
                    ui,
                    box_inner,
                    format!("⚠ {message}"),
                    egui::FontId::proportional(11.5 * scale),
                    p.danger_text,
                    3,
                );
            }
        }
    }

    let button_rect = at(pad, rect.height() - pad - button_h, inner_w, button_h);
    let mut footer = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(button_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    primary_button(&mut footer, &footer_text, Some("Enter"), true)
}

#[cfg(test)]
mod theme_tests {
    use super::*;
    use toolbox_core::studio::Category;

    #[test]
    fn studio_wears_each_menu_theme_and_keeps_categories_legible() {
        let catalog = toolbox_radial::builtin_catalog();
        let mut looks = Vec::new();
        for name in ["memphis", "noturno", "bege", "pixel", "cyberpunk"] {
            let theme = catalog.resolve(name).expect("tema");
            let p = crate::window_style::from_theme(&theme);
            let c = colors(p);
            let w = &theme.window;
            assert_eq!(
                c.window_bg,
                egui::Color32::from_rgb(w.background.r, w.background.g, w.background.b),
                "{name}"
            );
            for cat in [
                None,
                Some(Category::Text),
                Some(Category::Dev),
                Some(Category::Data),
            ] {
                let tint = tint_for(super::super::ring::category_color(cat, p.accent), p);
                assert!(
                    crate::window_style::contrast_ratio(tint, p.panel) >= 3.0,
                    "{name}: categoria {cat:?} ilegível"
                );
            }
            looks.push(c.window_bg);
        }
        looks.dedup();
        assert_eq!(looks.len(), 5, "cada tema muda o Estúdio");
        // Memphis leva a sombra dura para os cartões do Estúdio.
        let memphis = crate::window_style::from_theme(&catalog.resolve("memphis").expect("tema"));
        assert!(memphis.shadow.is_some() && memphis.border_width >= 3.0);
    }
}
