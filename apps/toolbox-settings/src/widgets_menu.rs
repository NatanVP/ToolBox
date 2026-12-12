//! Widgets exclusivos da página Menu (estilo D1 · O mouse anotado).
//! Todas as cores saem de [`crate::window_style::current`] para funcionar em temas escuros e claros.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Vec2,
};
use toolbox_core::SideButton;
use toolbox_core::config::LONG_PRESS_RANGE_MS;

use crate::menu_model::{Badge, BadgeKind, ButtonMode, Category, Device, Inside};
use crate::widgets;
use crate::window_style::{self, WindowPalette};

/// Dimensões-alvo do mouse anotado na prancha `D1Anotado`.
pub const MOUSE_TARGET_W: f32 = 285.0;
pub const MOUSE_TARGET_H: f32 = 437.0;

/// Cor das linhas finas de anotação: branco 18% no escuro, preto 18% no claro.
fn callout_line_color(p: WindowPalette) -> Color32 {
    let ink = if p.dark { 255 } else { 0 };
    Color32::from_rgba_unmultiplied(ink, ink, ink, 46)
}

/// Luminância relativa aproximada (WCAG) para escolher tinta legível sobre a cor de um tema.
fn relative_luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// Tinta de maior contraste sobre `bg` (escuro `#10121A` ou claro `#F8F9FC`).
pub fn readable_ink_on(bg: Color32) -> Color32 {
    let dark = Color32::from_rgb(0x10, 0x12, 0x1a);
    let light = Color32::from_rgb(0xf8, 0xf9, 0xfc);
    let l_bg = relative_luminance(bg);
    let c_dark =
        (l_bg.max(relative_luminance(dark)) + 0.05) / (l_bg.min(relative_luminance(dark)) + 0.05);
    let c_light =
        (l_bg.max(relative_luminance(light)) + 0.05) / (l_bg.min(relative_luminance(light)) + 0.05);
    if c_dark >= c_light { dark } else { light }
}

/// Cor de categoria para o ícone da lista de ações, com contraste adequado no escuro e no claro.
pub fn category_color(category: Category, p: WindowPalette) -> Color32 {
    if p.dark {
        match category {
            Category::Text => Color32::from_rgb(0x7a, 0xa2, 0xff),
            Category::Capture => Color32::from_rgb(0x4c, 0xc3, 0x8a),
            Category::Dictation => Color32::from_rgb(0xff, 0x7a, 0x8a),
            Category::Ai => Color32::from_rgb(0xb8, 0x96, 0xff),
            Category::Apps => Color32::from_rgb(0xf5, 0xa6, 0x23),
            Category::System => Color32::from_rgb(0x4c, 0xc2, 0xff),
            Category::Drawers => Color32::from_rgb(0xe0, 0xb0, 0x60),
        }
    } else {
        match category {
            Category::Text => Color32::from_rgb(0x1f, 0x4a, 0xb8),
            Category::Capture => Color32::from_rgb(0x14, 0x61, 0x38),
            Category::Dictation => Color32::from_rgb(0xa8, 0x1f, 0x36),
            Category::Ai => Color32::from_rgb(0x5b, 0x2e, 0xa6),
            Category::Apps => Color32::from_rgb(0x8f, 0x4b, 0x00),
            Category::System => Color32::from_rgb(0x0e, 0x5a, 0x78),
            Category::Drawers => Color32::from_rgb(0x6e, 0x4c, 0x14),
        }
    }
}

/// Mouse visto de cima (`assets/mouse.svg`, ~285×437 px), com os dois botões laterais
/// clicáveis, linhas finas até os rótulos ("Botão da frente" no alto, "Botão de trás"
/// embaixo) e a frase do que cada um faz. O botão escolhido fica no destaque; o que está sob o
/// ponteiro ganha contorno mais grosso. Devolve `true` se o usuário trocou o botão ativo.
pub fn annotated_mouse(
    ui: &mut egui::Ui,
    selected: &mut SideButton,
    forward_sentence: &str,
    back_sentence: &str,
) -> bool {
    let p = window_style::current();
    let avail_w = ui.available_width().max(220.0);
    let width = avail_w.min(MOUSE_TARGET_W.max(avail_w.min(320.0)));
    let scale = (width / MOUSE_TARGET_W).clamp(0.78, 1.0);
    let height = (MOUSE_TARGET_H * scale).round();

    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);

    // Anotação do alto ("Botão da frente") e de baixo ("Botão de trás").
    let top_band = Rect::from_min_max(
        Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
        Pos2::new(rect.right() - 4.0, rect.top() + 56.0 * scale),
    );
    let bottom_band = Rect::from_min_max(
        Pos2::new(rect.left() + 4.0, rect.bottom() - 56.0 * scale),
        Pos2::new(rect.right() - 4.0, rect.bottom() - 2.0),
    );

    // O desenho entre as faixas, com folga à esquerda para as linhas de chamada.
    let area = Rect::from_min_max(
        Pos2::new(rect.left() + 26.0 * scale, top_band.bottom() + 6.0),
        Pos2::new(rect.right() - 4.0, bottom_band.top() - 6.0),
    );
    let drawing = fit_drawing(Drawing::Mouse, area);
    let button_rect = |id: &str| {
        part_rect(Drawing::Mouse, drawing, id)
            .unwrap_or_else(|| Rect::from_center_size(drawing.center(), Vec2::splat(20.0)))
    };

    let mut changed = false;
    let buttons = [
        (SideButton::Forward, "botao-frente", "Botão da frente", true),
        (SideButton::Back, "botao-tras", "Botão de trás", false),
    ];
    let mut responses = Vec::with_capacity(2);
    for (button, id, label, _) in buttons {
        let btn_rect = button_rect(id);
        let response = ui.interact(
            btn_rect.expand2(Vec2::new(8.0, 3.0)),
            ui.make_persistent_id(("d1-mouse-btn", label)),
            Sense::click(),
        );
        responses.push((button, btn_rect, response));
    }
    let states: Vec<(&str, PartState)> = buttons
        .iter()
        .zip(&responses)
        .map(|((button, id, _, _), (_, _, response))| {
            (
                *id,
                PartState {
                    used: *selected == *button,
                    focus: response.hovered() || response.has_focus(),
                },
            )
        })
        .collect();
    paint_drawing(ui, Drawing::Mouse, drawing, &states);

    for ((button, _, label, is_top), (_, btn_rect, response)) in buttons.iter().zip(responses) {
        let active = *selected == *button;
        if response.has_focus() {
            painter.rect_stroke(
                btn_rect.expand(3.0),
                CornerRadius::same(8),
                window_style::focus_stroke(&p),
                StrokeKind::Outside,
            );
        }

        // Linha fina (branco 18% / preto 18%) saindo do botão lateral até o rótulo.
        let line_color = if active {
            p.accent_ink.gamma_multiply(0.75)
        } else {
            callout_line_color(p)
        };
        let anchor = Pos2::new(btn_rect.left(), btn_rect.center().y);
        let elbow_x = (rect.left() + 14.0 * scale).min(anchor.x - 16.0 * scale);
        let target_y = if *is_top {
            top_band.bottom() + 2.0
        } else {
            bottom_band.top() - 2.0
        };
        painter.circle_filled(anchor, 2.5, line_color);
        painter.add(egui::Shape::line(
            vec![
                anchor,
                Pos2::new(elbow_x, anchor.y),
                Pos2::new(elbow_x, target_y),
                Pos2::new(elbow_x + 14.0 * scale, target_y),
            ],
            Stroke::new(1.0, line_color),
        ));

        response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, active, *label));
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && *selected != *button
        {
            *selected = *button;
            changed = true;
        }
    }

    // Rótulo e frase de cada botão (também clicáveis para facilitar a escolha).
    for (button, band, title, sentence, id_salt) in [
        (
            SideButton::Forward,
            top_band,
            "Botão da frente",
            forward_sentence,
            "d1-mouse-top-label",
        ),
        (
            SideButton::Back,
            bottom_band,
            "Botão de trás",
            back_sentence,
            "d1-mouse-bottom-label",
        ),
    ] {
        let active = *selected == button;
        let resp = ui.interact(band, ui.make_persistent_id(id_salt), Sense::click());
        if resp.hovered() {
            painter.rect_filled(band, CornerRadius::same(8), window_style::hover_overlay(&p));
        }
        if resp.has_focus() {
            painter.rect_stroke(
                band,
                CornerRadius::same(8),
                window_style::focus_stroke(&p),
                StrokeKind::Inside,
            );
        }
        // Indicador discreto à esquerda do título quando ativo.
        let text_left = band.left() + 10.0;
        let title_y = band.top() + 8.0;
        let title_color = if active { p.text } else { p.muted };
        let mut title_fmt = egui::TextFormat::simple(FontId::proportional(13.5), title_color);
        title_fmt.coords = egui::epaint::text::VariationCoords::new([(
            "wght",
            if active { 650.0 } else { 550.0 },
        )]);
        let mut title_job = egui::text::LayoutJob::single_section(title.to_owned(), title_fmt);
        title_job.wrap =
            egui::text::TextWrapping::truncate_at_width((band.width() - 20.0).max(40.0));
        let title_galley = painter.layout_job(title_job);
        painter.galley(Pos2::new(text_left, title_y), title_galley, title_color);

        let sent_fmt = egui::TextFormat::simple(FontId::proportional(12.0), p.muted);
        let mut sent_job = egui::text::LayoutJob::single_section(sentence.to_owned(), sent_fmt);
        sent_job.wrap =
            egui::text::TextWrapping::truncate_at_width((band.width() - 20.0).max(40.0));
        let sent_galley = painter.layout_job(sent_job);
        painter.galley(
            Pos2::new(text_left, band.top() + 28.0 * scale.min(1.0)),
            sent_galley,
            p.muted,
        );

        let accessible = format!("{title}: {sentence}");
        resp.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, active, &accessible));
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && *selected != button
        {
            *selected = button;
            changed = true;
        }
    }

    changed
}

/// Trilho de modos abaixo do mouse: "Menu radial | Uma ação | Atalho", com até 320 px.
pub fn button_mode_rail(ui: &mut egui::Ui, current: Option<ButtonMode>) -> Option<ButtonMode> {
    let p = window_style::current();
    let total_w = ui.available_width().clamp(220.0, 320.0);
    let height = 38.0;
    let (track, _) = ui.allocate_exact_size(Vec2::new(total_w, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(track, p.radius, p.surface);
    painter.rect_stroke(
        track,
        p.radius,
        Stroke::new(p.border_width, p.border),
        StrokeKind::Inside,
    );

    let inner = track.shrink(3.0);
    let seg_w = inner.width() / ButtonMode::ALL.len() as f32;
    let radius = (p.radius - 2.0).max(2.0);
    let mut picked = None;

    for (index, mode) in ButtonMode::ALL.into_iter().enumerate() {
        let seg = Rect::from_min_size(
            Pos2::new(inner.left() + index as f32 * seg_w, inner.top()),
            Vec2::new(seg_w, inner.height()),
        );
        let active = current == Some(mode);
        let resp = ui.interact(
            seg,
            ui.make_persistent_id(("d1-mode-rail", mode.label())),
            Sense::click(),
        );
        if active {
            painter.rect_filled(seg, radius, p.surface_2);
            painter.rect_filled(seg, radius, window_style::selected_overlay(&p));
            painter.rect_stroke(
                seg,
                radius,
                Stroke::new(1.5, p.accent_ink),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            painter.rect_filled(seg, radius, window_style::hover_overlay(&p));
        }
        if resp.has_focus() {
            painter.rect_stroke(
                seg,
                radius,
                window_style::focus_stroke(&p),
                StrokeKind::Inside,
            );
        }
        let color = if active || resp.hovered() {
            p.text
        } else {
            p.muted
        };
        let mut fmt = egui::TextFormat::simple(FontId::proportional(12.0), color);
        if active {
            fmt.coords = egui::epaint::text::VariationCoords::new([("wght", 600.0)]);
        }
        let mut job = egui::text::LayoutJob::single_section(mode.label().to_owned(), fmt);
        job.wrap = egui::text::TextWrapping::truncate_at_width((seg.width() - 8.0).max(20.0));
        let galley = painter.layout_job(job);
        painter.galley(seg.center() - galley.size() / 2.0, galley, color);

        resp.widget_info(|| {
            egui::WidgetInfo::selected(Role::RadioButton, true, active, mode.label())
        });
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            picked = Some(mode);
        }
    }

    picked
}

/// Etiqueta de tema próprio de uma gaveta: ícone de pincel + nome do tema em 11 px, sobre a cor
/// do tema, com contraste garantido.
pub fn drawer_theme_tag(
    painter: &egui::Painter,
    center_x: f32,
    center_y: f32,
    max_width: f32,
    theme_title: &str,
    theme_accent: Color32,
) {
    let ink = readable_ink_on(theme_accent);
    let brush_w = 10.0;
    let gap = 4.0;
    let pad_x = 7.0;
    let text_max = (max_width - pad_x * 2.0 - brush_w - gap).max(24.0);

    let mut fmt = egui::TextFormat::simple(FontId::proportional(11.0), ink);
    fmt.coords = egui::epaint::text::VariationCoords::new([("wght", 600.0)]);
    let mut job = egui::text::LayoutJob::single_section(theme_title.to_owned(), fmt);
    job.wrap = egui::text::TextWrapping::truncate_at_width(text_max);
    let galley = painter.layout_job(job);

    let pill_w = (pad_x * 2.0 + brush_w + gap + galley.size().x).min(max_width);
    let pill_h = 18.0;
    let rect = Rect::from_center_size(Pos2::new(center_x, center_y), Vec2::new(pill_w, pill_h));

    painter.rect_filled(rect, CornerRadius::same(9), theme_accent);

    // Ícone de pincel desenhado em vetor (cabo + ponteira + cerdas).
    let brush_rect = Rect::from_center_size(
        Pos2::new(rect.left() + pad_x + brush_w / 2.0, rect.center().y),
        Vec2::splat(brush_w),
    );
    paint_brush_icon(painter, brush_rect, ink);

    let text_x = brush_rect.right() + gap;
    painter.galley(
        Pos2::new(text_x, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
}

/// Pincel pequeno em vetor (cabo diagonal + cerdas) para a etiqueta de tema da gaveta.
fn paint_brush_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let l = rect.left();
    let t = rect.top();
    let w = rect.width();
    let h = rect.height();
    // Cabo diagonal do canto superior direito até o meio.
    painter.line_segment(
        [
            Pos2::new(l + w * 0.88, t + h * 0.12),
            Pos2::new(l + w * 0.44, t + h * 0.56),
        ],
        Stroke::new(1.6, color),
    );
    // Cerdas/ponta do pincel no canto inferior esquerdo.
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(l + w * 0.48, t + h * 0.52),
            Pos2::new(l + w * 0.54, t + h * 0.72),
            Pos2::new(l + w * 0.12, t + h * 0.88),
            Pos2::new(l + w * 0.28, t + h * 0.46),
        ],
        color,
        Stroke::NONE,
    ));
}

/// Bolinha clicável de tema para o inspetor de gaveta (herdar ou tema específico).
pub fn theme_dot_swatch(
    ui: &mut egui::Ui,
    accent: Color32,
    is_inherit: bool,
    selected: bool,
    label: &str,
) -> egui::Response {
    let p = window_style::current();
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let painter = ui.painter();
    let fill = if is_inherit { p.panel } else { accent };
    painter.circle_filled(rect.center(), 10.5, fill);
    if response.hovered() {
        painter.circle_filled(rect.center(), 10.5, window_style::hover_overlay(&p));
    }
    let ring = if response.has_focus() {
        window_style::focus_stroke(&p)
    } else if selected {
        Stroke::new(2.0, p.accent_ink)
    } else if is_inherit {
        Stroke::new(1.5, accent)
    } else {
        Stroke::new(1.0, p.border)
    };
    painter.circle_stroke(rect.center(), 12.5, ring);
    if is_inherit {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "H",
            FontId::proportional(10.5),
            p.text,
        );
    }
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, selected, label));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Texto mostrado dentro de um keycap ([`crate::menu_model::key_label`]).
fn keycap_text(key: &str) -> String {
    crate::menu_model::key_label(key)
}

fn keycap_galley(
    painter: &egui::Painter,
    key: &str,
    max_width: Option<f32>,
) -> std::sync::Arc<egui::Galley> {
    let p = window_style::current();
    let label = keycap_text(key);
    let size = if label.contains('+') { 9.5 } else { 10.5 };
    match max_width {
        Some(max_w) => {
            let fmt = egui::TextFormat::simple(FontId::monospace(size), p.accent_text);
            let mut job = egui::text::LayoutJob::single_section(label, fmt);
            job.wrap = egui::text::TextWrapping::truncate_at_width((max_w - 8.0).max(12.0));
            painter.layout_job(job)
        }
        None => painter.layout_no_wrap(label, FontId::monospace(size), p.accent_text),
    }
}

/// Tamanho ocupado pelo keycap de `key`, limitado a `max_width` quando informado.
pub fn keycap_size(painter: &egui::Painter, key: &str, max_width: Option<f32>) -> Vec2 {
    let galley = keycap_galley(painter, key, max_width);
    let width = (galley.size().x + 8.0).max(17.0);
    let width = match max_width {
        Some(max_w) => width.min(max_w.max(17.0)),
        None => width,
    };
    Vec2::new(width, 16.0)
}

/// Tecla ou combinação de um item num "keycap" pequeno, com o canto superior esquerdo em `at`.
pub fn keycap(painter: &egui::Painter, at: Pos2, key: &str, max_width: Option<f32>) {
    let p = window_style::current();
    let galley = keycap_galley(painter, key, max_width);
    let width = (galley.size().x + 8.0).max(17.0);
    let width = match max_width {
        Some(max_w) => width.min(max_w.max(17.0)),
        None => width,
    };
    let rect = Rect::from_min_size(at, Vec2::new(width, 16.0));
    painter.rect_filled(rect, CornerRadius::same(4), p.accent_2);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, p.accent_text);
}

/// Campo grande (48 px) para digitar a combinação de teclas no modo Atalho.
pub fn shortcut_combo_field(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    text: &mut String,
    has_error: bool,
) -> egui::Response {
    let p = window_style::current();
    let id = ui.make_persistent_id(id);
    let focused = ui.memory(|m| m.has_focus(id));
    let stroke = if focused {
        window_style::focus_stroke(&p)
    } else if has_error {
        Stroke::new(1.5, p.danger)
    } else {
        Stroke::new(p.border_width, p.border)
    };
    let width = ui.available_width().max(140.0);
    egui::Frame::new()
        .fill(p.panel)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_size(Vec2::new((width - 28.0).max(80.0), 28.0));
            let resp = ui.add(
                egui::TextEdit::singleline(text)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .desired_width((width - 28.0).max(80.0))
                    .font(FontId::monospace(18.0))
                    .hint_text(
                        egui::RichText::new("Alt+Tab")
                            .font(FontId::monospace(18.0))
                            .color(p.muted),
                    )
                    .text_color(p.text),
            );
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(Role::TextInput, ui.is_enabled(), "Teclas do atalho")
            });
            resp
        })
        .inner
}

/// Ficha pronta clicável (36 px) no modo Atalho (Alt+Tab, Meta+Tab, Meta, etc.).
pub fn shortcut_preset_chip(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let p = window_style::current();
    let font = FontId::monospace(12.5);
    let galley = ui.painter().layout_no_wrap(label.into(), font, p.text);
    let width = (galley.size().x + 22.0).max(52.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let fill = if active { p.surface_2 } else { p.surface };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    if active {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(8),
            window_style::selected_overlay(&p),
        );
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), window_style::hover_overlay(&p));
    }
    let stroke = if response.has_focus() {
        window_style::focus_stroke(&p)
    } else if active {
        Stroke::new(1.5, p.accent_ink)
    } else {
        Stroke::new(p.border_width, p.border)
    };
    ui.painter()
        .rect_stroke(rect, CornerRadius::same(8), stroke, StrokeKind::Inside);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.text);
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, active, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Estado do controle "Tempo para abrir": o aviso de valor ajustado, o texto em edição e a
/// área de teste (aberta pelo botão "Testar"; `held_since` só existe com o clique segurado).
#[derive(Debug, Default)]
pub struct LongPressControl {
    notice: Option<String>,
    text: Option<String>,
    testing: bool,
    held_since: Option<f64>,
}

/// Frase de ajuda que acompanha o tempo escolhido.
fn long_press_help(ms: u32) -> &'static str {
    match ms {
        ..200 => "Rápido: abre quase na hora",
        200..=400 => "Normal",
        _ => "Calmo: evita abrir sem querer",
    }
}

/// Linha "Tempo para abrir": slider, campo em ms, ajuda e área de teste. O valor nunca sai
/// de [`LONG_PRESS_RANGE_MS`]. Devolve `true` enquanto um gesto está em curso (arraste no
/// slider ou digitação no campo).
pub fn long_press_control(ui: &mut egui::Ui, state: &mut LongPressControl, ms: &mut u32) -> bool {
    let mut active = false;
    let p = window_style::current();
    let (min, max) = (*LONG_PRESS_RANGE_MS.start(), *LONG_PRESS_RANGE_MS.end());
    ui.label(egui::RichText::new("Tempo para abrir").color(p.text));
    ui.horizontal(|ui| {
        let (changed, dragging) = long_press_slider(ui, ms);
        active = dragging;
        if changed {
            state.notice = None;
            state.text = None;
        }
        let mut text = state.text.clone().unwrap_or_else(|| ms.to_string());
        let response = ui.add(
            egui::TextEdit::singleline(&mut text)
                .id_salt("long-press-ms")
                .char_limit(5)
                // Cabe "10000" com a borda grossa e o canto arredondado do Adesivo.
                .desired_width(48.0)
                .text_color(p.text)
                .frame(
                    egui::Frame::new()
                        .fill(p.surface)
                        .stroke(Stroke::new(p.border_width, p.border))
                        .corner_radius(p.radius)
                        .inner_margin(egui::Margin::symmetric(8, 6)),
                ),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(Role::TextInput, true, "Tempo para abrir em ms")
        });
        // Cada tecla já vale (limitada à faixa): Ctrl+S com o campo aberto grava o que se vê
        // no slider. O texto digitado só é trocado pelo valor valendo quando o foco sai.
        if response.changed()
            && let Ok(typed) = text.trim().parse::<u32>()
        {
            *ms = typed.clamp(min, max);
            state.notice =
                (typed != *ms).then(|| format!("Use de {min} a {max} ms; ficou em {ms}."));
        }
        active |= response.has_focus();
        state.text = response.has_focus().then_some(text);
        ui.label(egui::RichText::new("ms").color(p.muted));
    });
    ui.label(
        egui::RichText::new(long_press_help(*ms))
            .size(12.0)
            .color(p.muted),
    );
    if let Some(notice) = &state.notice {
        ui.label(egui::RichText::new(notice).size(12.0).color(p.danger_text));
    }
    if widgets::action_button(ui, "Testar", false, 0.0).clicked() {
        state.testing = !state.testing;
    }
    if state.testing {
        long_press_test_area(ui, state, *ms);
    }
    active
}

/// Devolve (valor mudou, ponteiro segurado no slider).
fn long_press_slider(ui: &mut egui::Ui, ms: &mut u32) -> (bool, bool) {
    let p = window_style::current();
    let (min, max) = (*LONG_PRESS_RANGE_MS.start(), *LONG_PRESS_RANGE_MS.end());
    let width = (ui.available_width() - 96.0).max(80.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click_and_drag());
    if response.has_focus() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
    let track = rect.shrink2(Vec2::new(7.0, 0.0));
    let old = *ms;
    if let Some(pos) = response.interact_pointer_pos() {
        let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
        // De 10 em 10 ms: precisão de sobra para o dedo.
        *ms = (((min as f32 + t * (max - min) as f32) / 10.0).round() as u32 * 10).clamp(min, max);
        response.request_focus();
    }
    if response.has_focus() {
        let (left, right) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
            )
        });
        if left {
            *ms = ms.saturating_sub(10).max(min);
        }
        if right {
            *ms = ms.saturating_add(10).min(max);
        }
    }
    let t = (ms.saturating_sub(min) as f32 / (max - min) as f32).clamp(0.0, 1.0);
    let knob = Pos2::new(track.left() + t * track.width(), rect.center().y);
    ui.painter().line_segment(
        [track.left_center(), track.right_center()],
        Stroke::new(4.0, p.border),
    );
    ui.painter()
        .line_segment([track.left_center(), knob], Stroke::new(4.0, p.accent_ink));
    ui.painter().circle_filled(knob, 7.0, p.accent);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(8),
            window_style::focus_stroke(&p),
            StrokeKind::Inside,
        );
    }
    let value = f64::from(*ms);
    response.widget_info(|| egui::WidgetInfo::slider(true, value, "Tempo para abrir"));
    let dragging = response.is_pointer_button_down_on();
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
    (*ms != old, dragging)
}

/// Área de 120×80: segurar o clique enche a barra no tempo escolhido. Só pede repintura
/// enquanto o clique está segurado e a barra ainda não encheu.
fn long_press_test_area(ui: &mut egui::Ui, state: &mut LongPressControl, ms: u32) {
    let p = window_style::current();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(120.0, 80.0), Sense::click_and_drag());
    let now = ui.input(|i| i.time);
    let progress = if response.is_pointer_button_down_on() {
        let since = *state.held_since.get_or_insert(now);
        let progress = ((now - since) * 1000.0 / f64::from(ms)).clamp(0.0, 1.0) as f32;
        if progress < 1.0 {
            ui.ctx().request_repaint();
        }
        progress
    } else {
        state.held_since = None;
        0.0
    };
    let painter = ui.painter();
    painter.rect_filled(rect, p.radius, p.surface);
    painter.rect_stroke(
        rect,
        p.radius,
        Stroke::new(p.border_width, p.border),
        StrokeKind::Inside,
    );
    let text = if progress >= 1.0 {
        "Abriu"
    } else {
        "Segure aqui"
    };
    painter.text(
        rect.center() - Vec2::new(0.0, 4.0),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(12.0),
        p.text,
    );
    if progress > 0.0 {
        let bar = Rect::from_min_size(
            rect.left_bottom() - Vec2::new(0.0, 8.0),
            Vec2::new(rect.width() * progress, 8.0),
        );
        painter.rect_filled(bar, 0.0, p.accent);
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(Role::Button, true, "Área de teste: segure o clique")
    });
}

// ------------------------------------------------------------------------------------------
// Abas Mouse | Controle e selos de atalho no anel
// ------------------------------------------------------------------------------------------

/// Tinta escura dos selos e do texto sobre o âmbar (fixa nas duas paletas, como no mockup).
const BADGE_INK: Color32 = Color32::from_rgb(0x1b, 0x20, 0x33);
/// Âmbar do selo do controle.
const BADGE_AMBER: Color32 = Color32::from_rgb(0xf2, 0xa9, 0x3b);
/// Altura do selo normal e do pequeno (na pílula "dentro:").
pub const BADGE_H: f32 = 22.0;
pub const SMALL_BADGE_H: f32 = 16.0;
/// Largura máxima de um selo (combinações longas ganham reticências).
const BADGE_MAX_W: f32 = 84.0;

/// Cores de um selo. O do aparelho da aba é cheio (keycap branco; botão escuro com nome em
/// âmbar). O do outro aparelho fica vazado: fundo do painel, contorno fino e o texto na cor do
/// texto. Esmaece pela forma, sem transparência, para o texto continuar legível.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BadgeColors {
    pub fill: Color32,
    pub ink: Color32,
    pub border: Color32,
}

pub fn badge_colors(badge: &Badge, p: &WindowPalette) -> BadgeColors {
    match (badge.strong, badge.kind) {
        (true, BadgeKind::Key) => BadgeColors {
            fill: Color32::WHITE,
            ink: BADGE_INK,
            border: p.border,
        },
        (true, BadgeKind::Pad) => BadgeColors {
            fill: BADGE_INK,
            ink: BADGE_AMBER,
            border: BADGE_AMBER,
        },
        (false, _) => BadgeColors {
            fill: p.panel,
            ink: p.text,
            border: p.muted,
        },
    }
}

/// Seletor grande "Mouse | Controle" no topo da página. Devolve o aparelho escolhido num clique.
pub fn device_tabs(ui: &mut egui::Ui, current: Device) -> Option<Device> {
    let p = window_style::current();
    let font = FontId::new(14.0, egui::FontFamily::Name(p.font_title.into()));
    let tabs = [(Device::Mouse, "Mouse"), (Device::Pad, "Controle")];
    let galleys: Vec<_> = tabs
        .iter()
        .map(|(_, label)| {
            ui.painter()
                .layout_no_wrap((*label).to_owned(), font.clone(), p.text)
        })
        .collect();
    let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 36.0 + 22.0).collect();
    let size = Vec2::new(widths.iter().sum(), 40.0);
    let (outer, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    let radius = CornerRadius::same(12);
    if let Some(shadow) = p.shadow {
        let offset = Vec2::new(f32::from(shadow.offset[0]), f32::from(shadow.offset[1]));
        painter.rect_filled(outer.translate(offset), radius, shadow.color);
    }
    painter.rect_filled(outer, radius, p.surface);
    let mut chosen = None;
    let mut left = outer.left();
    for (i, ((device, label), galley)) in tabs.iter().zip(galleys).enumerate() {
        let rect = Rect::from_min_size(Pos2::new(left, outer.top()), Vec2::new(widths[i], 40.0));
        left = rect.right();
        let on = *device == current;
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("menu-device", i)),
            Sense::click(),
        );
        let corner = if i == 0 {
            CornerRadius {
                nw: 12,
                sw: 12,
                ne: 0,
                se: 0,
            }
        } else {
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 12,
                se: 12,
            }
        };
        if on {
            painter.rect_filled(rect, corner, p.accent);
        } else if response.hovered() {
            painter.rect_filled(rect, corner, window_style::hover_overlay(&p));
        }
        let ink = if on { p.accent_text } else { p.text };
        let icon = Rect::from_center_size(
            Pos2::new(rect.left() + 26.0, rect.center().y),
            Vec2::splat(18.0),
        );
        match device {
            Device::Mouse => paint_mouse_glyph(painter, icon, ink),
            Device::Pad => paint_pad_glyph(painter, icon, ink),
        }
        painter.galley(
            Pos2::new(icon.right() + 8.0, rect.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
        if i > 0 {
            painter.vline(
                rect.left(),
                outer.y_range(),
                Stroke::new(p.border_width.max(1.0), p.border),
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                corner,
                window_style::focus_stroke(&p),
                StrokeKind::Inside,
            );
        }
        response.widget_info(|| egui::WidgetInfo::selected(Role::Tab, true, on, *label));
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && !on
        {
            chosen = Some(*device);
        }
    }
    painter.rect_stroke(
        outer,
        radius,
        Stroke::new(p.border_width.max(1.0), p.border),
        StrokeKind::Inside,
    );
    chosen
}

fn paint_mouse_glyph(painter: &egui::Painter, rect: Rect, ink: Color32) {
    let body = Rect::from_center_size(rect.center(), Vec2::new(11.0, 17.0));
    painter.rect_stroke(
        body,
        CornerRadius::same(6),
        Stroke::new(1.8, ink),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            Pos2::new(body.center().x, body.top() + 3.0),
            Pos2::new(body.center().x, body.top() + 7.0),
        ],
        Stroke::new(1.8, ink),
    );
}

fn paint_pad_glyph(painter: &egui::Painter, rect: Rect, ink: Color32) {
    let body = Rect::from_center_size(rect.center(), Vec2::new(20.0, 13.0));
    painter.rect_stroke(
        body,
        CornerRadius::same(6),
        Stroke::new(1.8, ink),
        StrokeKind::Inside,
    );
    let cross = Pos2::new(body.left() + 6.0, body.center().y);
    let stroke = Stroke::new(1.6, ink);
    painter.line_segment([cross - Vec2::X * 2.5, cross + Vec2::X * 2.5], stroke);
    painter.line_segment([cross - Vec2::Y * 2.5, cross + Vec2::Y * 2.5], stroke);
    painter.circle_filled(Pos2::new(body.right() - 5.5, body.center().y), 1.6, ink);
}

/// Texto do selo, já na cor final (apagada quando o selo é do outro aparelho).
fn badge_galley(
    painter: &egui::Painter,
    badge: &Badge,
    small: bool,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let size = match (small, badge.kind) {
        (true, _) => 9.5,
        (false, BadgeKind::Key) => 11.5,
        (false, BadgeKind::Pad) => 10.5,
    };
    let ink = badge_colors(badge, &window_style::current()).ink;
    let mut fmt = egui::TextFormat::simple(FontId::proportional(size), ink);
    fmt.coords = egui::epaint::text::VariationCoords::new([("wght", 760.0)]);
    let mut job = egui::text::LayoutJob::single_section(badge.text.clone(), fmt);
    job.wrap = egui::text::TextWrapping::truncate_at_width((max_w - 8.0).max(8.0));
    painter.layout_job(job)
}

/// Tamanho de um selo de atalho de no máximo `max_w` de largura.
pub fn badge_size(painter: &egui::Painter, badge: &Badge, small: bool, max_w: f32) -> Vec2 {
    let h = if small { SMALL_BADGE_H } else { BADGE_H };
    let w = badge_galley(painter, badge, small, max_w).size().x + if small { 8.0 } else { 10.0 };
    Vec2::new(w.clamp(h, max_w.max(h)), h)
}

/// Selo de atalho em `rect`: tecla num keycap branco com sombra de baixo; botão do controle
/// num selo redondo escuro com o nome em âmbar. O selo do outro aparelho fica apagado.
pub fn paint_badge(painter: &egui::Painter, rect: Rect, badge: &Badge, small: bool) {
    let p = window_style::current();
    let colors = badge_colors(badge, &p);
    let galley = badge_galley(painter, badge, small, rect.width());
    let stroke_w = match (badge.strong, small) {
        (false, _) => 1.0,
        (true, true) => 1.5,
        (true, false) => 2.0,
    };
    let radius = match badge.kind {
        BadgeKind::Key => CornerRadius::same(if small { 4 } else { 6 }),
        BadgeKind::Pad => CornerRadius::same(u8::MAX),
    };
    // Só o keycap cheio tem a sombra de baixo.
    if badge.strong && badge.kind == BadgeKind::Key {
        painter.rect_filled(rect.translate(Vec2::Y * 2.0), radius, p.border);
    }
    painter.rect_filled(rect, radius, colors.fill);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(stroke_w, colors.border),
        StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, colors.ink);
}

/// Os selos de uma vaga do anel vão empilhados de pé nas vagas laterais (1–3 e 5–7) e
/// deitados nas do eixo vertical (0 em cima, 4 embaixo).
pub fn badges_vertical(slot: usize) -> bool {
    !matches!(slot % 8, 0 | 4)
}

/// Canto superior esquerdo do grupo de selos (`size`) de uma vaga: por fora do item, a `gap`
/// dele, à direita (vagas 1–3), à esquerda (5–7), em cima (0) ou embaixo (4).
pub fn badge_group_origin(slot_rect: Rect, slot: usize, size: Vec2, gap: f32) -> Pos2 {
    match slot % 8 {
        0 => Pos2::new(
            slot_rect.center().x - size.x / 2.0,
            slot_rect.top() - gap - size.y,
        ),
        4 => Pos2::new(
            slot_rect.center().x - size.x / 2.0,
            slot_rect.bottom() + gap,
        ),
        1..=3 => Pos2::new(slot_rect.right() + gap, slot_rect.center().y - size.y / 2.0),
        _ => Pos2::new(
            slot_rect.left() - gap - size.x,
            slot_rect.center().y - size.y / 2.0,
        ),
    }
}

/// Largura que um selo pode ter por fora da vaga: nas laterais, até a borda de `bounds` (a
/// área do anel); em cima e embaixo, a de sempre. Nunca menos que um selo quadrado.
pub fn badge_room(slot_rect: Rect, slot: usize, bounds: Rect, gap: f32) -> f32 {
    let room = match slot % 8 {
        0 | 4 => BADGE_MAX_W,
        1..=3 => bounds.right() - slot_rect.right() - gap,
        _ => slot_rect.left() - bounds.left() - gap,
    };
    room.clamp(BADGE_H, BADGE_MAX_W)
}

/// Desenha os selos de uma vaga por fora dela, sem passar de `bounds` nas laterais.
pub fn paint_slot_badges(
    painter: &egui::Painter,
    slot_rect: Rect,
    slot: usize,
    badges: &[Badge],
    bounds: Rect,
) {
    const GAP: f32 = 4.0;
    if badges.is_empty() {
        return;
    }
    let room = badge_room(slot_rect, slot, bounds, 6.0);
    let sizes: Vec<Vec2> = badges
        .iter()
        .map(|b| badge_size(painter, b, false, room))
        .collect();
    let vertical = badges_vertical(slot);
    let between = (sizes.len() - 1) as f32 * GAP;
    let total = if vertical {
        Vec2::new(
            sizes.iter().map(|s| s.x).fold(0.0, f32::max),
            sizes.iter().map(|s| s.y).sum::<f32>() + between,
        )
    } else {
        Vec2::new(sizes.iter().map(|s| s.x).sum::<f32>() + between, BADGE_H)
    };
    let origin = badge_group_origin(slot_rect, slot, total, 6.0);
    let mut cursor = origin;
    for (badge, size) in badges.iter().zip(sizes) {
        let at = if vertical {
            // Encostados no lado de dentro (perto do item).
            let x = if slot % 8 <= 4 {
                origin.x
            } else {
                origin.x + total.x - size.x
            };
            Pos2::new(x, cursor.y)
        } else {
            cursor
        };
        paint_badge(painter, Rect::from_min_size(at, size), badge, false);
        if vertical {
            cursor.y += size.y + GAP;
        } else {
            cursor.x += size.x + GAP;
        }
    }
}

/// Onde fica a pílula "dentro:" de uma gaveta, sem cobrir as vagas vizinhas: nas vagas do eixo
/// (0 e 4), ao lado direito do item, rente ao lado de fora do anel; nas laterais, logo abaixo
/// do item, alinhada à borda de fora (esquerda em 1–3, direita em 5–7).
pub fn inside_pill_rect(slot_rect: Rect, slot: usize, size: Vec2) -> Rect {
    let min = match slot % 8 {
        0 => Pos2::new(slot_rect.right() + 6.0, slot_rect.top()),
        4 => Pos2::new(slot_rect.right() + 6.0, slot_rect.bottom() - size.y),
        1..=3 => Pos2::new(slot_rect.left(), slot_rect.bottom() + 3.0),
        _ => Pos2::new(slot_rect.right() - size.x, slot_rect.bottom() + 3.0),
    };
    Rect::from_min_size(min, size)
}

/// Largura fixa da pílula "dentro:" (bordas, pasta e "dentro:") e a do "+N" (0 sem ele).
fn inside_pill_fixed(painter: &egui::Painter, inside: &Inside) -> (f32, f32) {
    let p = window_style::current();
    let label = painter
        .layout_no_wrap("dentro:".into(), FontId::proportional(10.5), p.muted)
        .size()
        .x;
    let extra = if inside.extra > 0 {
        painter
            .layout_no_wrap(
                format!("+{}", inside.extra),
                FontId::proportional(10.5),
                p.muted,
            )
            .size()
            .x
            + 3.0
    } else {
        0.0
    };
    (8.0 + 12.0 + 4.0 + label + 4.0 + 5.0, extra)
}

/// Medidas da pílula tracejada "dentro:" com os selos inteiros.
pub fn inside_pill_size(painter: &egui::Painter, inside: &Inside) -> Vec2 {
    let (fixed, extra) = inside_pill_fixed(painter, inside);
    let badges: f32 = inside
        .badges
        .iter()
        .map(|b| badge_size(painter, b, true, BADGE_MAX_W).x + 3.0)
        .sum();
    Vec2::new(fixed + badges + extra, 22.0)
}

/// Onde fica a pílula "dentro:" sem sair de `bounds` (a área visível do anel): ao lado do item
/// nas vagas 0 e 4 (à direita; à esquerda se lá couber mais) e embaixo nas laterais. Se não
/// couber inteira, encolhe: os selos ganham "…" e o "+N" continua visível.
pub fn inside_pill_layout(
    painter: &egui::Painter,
    slot_rect: Rect,
    slot: usize,
    inside: &Inside,
    bounds: Rect,
) -> Rect {
    let natural = inside_pill_size(painter, inside);
    let (fixed, extra) = inside_pill_fixed(painter, inside);
    let least = fixed + extra + inside.badges.len() as f32 * (SMALL_BADGE_H + 3.0);
    let fit = |room: f32| Vec2::new(natural.x.min(room).max(least), natural.y);
    match slot % 8 {
        0 | 4 => {
            let right = bounds.right() - slot_rect.right() - 6.0;
            let left = slot_rect.left() - 6.0 - bounds.left();
            if natural.x <= right || right >= left {
                inside_pill_rect(slot_rect, slot, fit(right))
            } else {
                let rect = inside_pill_rect(slot_rect, slot, fit(left));
                rect.translate(Vec2::X * (slot_rect.left() - 6.0 - rect.right()))
            }
        }
        1..=3 => inside_pill_rect(slot_rect, slot, fit(bounds.right() - slot_rect.left())),
        _ => inside_pill_rect(slot_rect, slot, fit(slot_rect.right() - bounds.left())),
    }
}

/// Lugares dos selos e do "+N" dentro da pílula `rect`: os selos dividem o espaço que sobra
/// (encurtados com "…" se preciso) e o "+N" vem logo depois.
pub fn inside_pill_slots(
    painter: &egui::Painter,
    inside: &Inside,
    rect: Rect,
) -> (Vec<Rect>, Option<Rect>) {
    let (fixed, extra) = inside_pill_fixed(painter, inside);
    let n = inside.badges.len().max(1) as f32;
    let room = rect.width() - fixed - extra;
    let each = (room / n - 3.0).clamp(SMALL_BADGE_H, BADGE_MAX_W);
    let mut x = rect.left() + fixed - 5.0;
    let mut badges = Vec::with_capacity(inside.badges.len());
    for badge in &inside.badges {
        let size = badge_size(painter, badge, true, each);
        badges.push(Rect::from_min_size(
            Pos2::new(x, rect.center().y - size.y / 2.0 - 1.0),
            size,
        ));
        x += size.x + 3.0;
    }
    let extra = (inside.extra > 0).then(|| {
        Rect::from_min_size(
            Pos2::new(x, rect.top()),
            Vec2::new(extra - 3.0, rect.height()),
        )
    });
    (badges, extra)
}

/// Pílula tracejada com ícone de pasta, "dentro:", até 3 selos pequenos e "+N".
pub fn paint_inside_pill(painter: &egui::Painter, rect: Rect, inside: &Inside, hovered: bool) {
    let p = window_style::current();
    painter.rect_filled(rect, CornerRadius::same(u8::MAX), p.panel);
    if hovered {
        painter.rect_filled(
            rect,
            CornerRadius::same(u8::MAX),
            window_style::hover_overlay(&p),
        );
    }
    let r = rect.height() / 2.0;
    let (l, t, rt, b) = (rect.left() + r, rect.top(), rect.right() - r, rect.bottom());
    let mut outline: Vec<Pos2> = Vec::new();
    for i in 0..=12 {
        let a = std::f32::consts::FRAC_PI_2 + i as f32 / 12.0 * std::f32::consts::PI;
        outline.push(Pos2::new(l, rect.center().y) + Vec2::new(a.cos(), -a.sin()) * r);
    }
    outline.push(Pos2::new(rt, b));
    for i in 0..=12 {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 / 12.0 * std::f32::consts::PI;
        outline.push(Pos2::new(rt, rect.center().y) + Vec2::new(a.cos(), -a.sin()) * r);
    }
    outline.push(Pos2::new(l, t));
    painter.extend(egui::Shape::dashed_line(
        &outline,
        Stroke::new(1.5, p.muted),
        4.0,
        3.0,
    ));
    // Pasta.
    let folder = Rect::from_min_size(
        Pos2::new(rect.left() + 8.0, rect.center().y - 4.5),
        Vec2::new(12.0, 9.0),
    );
    painter.rect_stroke(
        folder,
        CornerRadius::same(2),
        Stroke::new(1.4, p.muted),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            folder.left_top() + Vec2::new(1.0, 0.0),
            folder.left_top() + Vec2::new(5.0, -2.0),
        ],
        Stroke::new(1.4, p.muted),
    );
    let label = painter.layout_no_wrap("dentro:".into(), FontId::proportional(10.5), p.muted);
    painter.galley(
        Pos2::new(folder.right() + 4.0, rect.center().y - label.size().y / 2.0),
        label,
        p.muted,
    );
    let (slots, extra) = inside_pill_slots(painter, inside, rect);
    for (badge, at) in inside.badges.iter().zip(slots) {
        paint_badge(painter, at, badge, true);
    }
    if let Some(at) = extra {
        painter.text(
            at.left_center(),
            Align2::LEFT_CENTER,
            format!("+{}", inside.extra),
            FontId::proportional(10.5),
            p.muted,
        );
    }
}

// ------------------------------------------------------------------------------------------
// Desenhos do mouse e do controle (assets/*.svg)
// ------------------------------------------------------------------------------------------

const MOUSE_SVG: &str = include_str!("../assets/mouse.svg");
const PAD_SVG: &str = include_str!("../assets/controle.svg");

/// Cores neutras dos SVGs, trocadas pela paleta antes de rasterizar.
const NEUTRAL_OUTLINE: &str = "#1b2033";
const NEUTRAL_INNER: &str = "#a3a8b3";
const NEUTRAL_FILL: &str = "#f6f1e7";
const NEUTRAL_ACCENT: &str = "#f2a93b";

/// Qual desenho.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Drawing {
    Mouse,
    Pad,
}

impl Drawing {
    fn source(self) -> &'static str {
        match self {
            Self::Mouse => MOUSE_SVG,
            Self::Pad => PAD_SVG,
        }
    }
}

/// Estado de uma peça (id do SVG): com atalho (preenchida no destaque) e em foco (contorno
/// mais grosso).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PartState {
    pub used: bool,
    pub focus: bool,
}

/// `#rrggbb` de uma cor (sem alfa).
fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// As linhas internas: `muted` misturado ao preenchimento, como um `muted` com alfa.
fn inner_line_color(p: &WindowPalette) -> Color32 {
    let mix = |a: u8, b: u8| ((f32::from(a) * 0.55 + f32::from(b) * 0.45).round()) as u8;
    Color32::from_rgb(
        mix(p.muted.r(), p.surface.r()),
        mix(p.muted.g(), p.surface.g()),
        mix(p.muted.b(), p.surface.b()),
    )
}

/// Faixa `[início, fim)` da tag do elemento com `id`, se houver.
fn element_span(svg: &str, id: &str) -> Option<std::ops::Range<usize>> {
    let at = svg.find(&format!(" id=\"{id}\""))?;
    let start = svg[..at].rfind('<')?;
    let end = at + svg[at..].find('>')? + 1;
    Some(start..end)
}

/// Troca (ou acrescenta) o atributo `name` da tag.
fn set_attr(tag: &str, name: &str, value: &str) -> String {
    let key = format!(" {name}=\"");
    if let Some(at) = tag.find(&key) {
        let from = at + key.len();
        let to = from + tag[from..].find('"').unwrap_or(0);
        format!("{}{value}{}", &tag[..from], &tag[to..])
    } else {
        let at = tag.find(' ').unwrap_or(tag.len() - 1);
        format!("{} {name}=\"{value}\"{}", &tag[..at], &tag[at..])
    }
}

/// Lê um atributo numérico da tag.
fn attr_f32(tag: &str, name: &str) -> Option<f32> {
    let key = format!(" {name}=\"");
    let from = tag.find(&key)? + key.len();
    tag[from..].split('"').next()?.parse().ok()
}

fn edit(svg: &mut String, id: &str, change: impl FnOnce(&str) -> String) {
    if let Some(span) = element_span(svg, id) {
        let tag = change(&svg[span.clone()]);
        svg.replace_range(span, &tag);
    }
}

/// O SVG pronto para rasterizar: estados das peças aplicados por id e as quatro cores neutras
/// trocadas pela paleta. Os `<text>` saem (as letras são desenhadas pelo egui, na fonte da
/// janela). No controle, gatilho (`lt`/`rt`) sem atalho fica tracejado e sem a seta.
pub fn styled_svg(drawing: Drawing, p: &WindowPalette, parts: &[(&str, PartState)]) -> String {
    let mut svg = drawing.source().to_owned();
    while let Some(start) = svg.find("<text") {
        let end = svg[start..]
            .find("</text>")
            .map_or(svg.len(), |e| start + e + "</text>".len());
        svg.replace_range(start..end, "");
    }
    let state = |id: &str| {
        parts
            .iter()
            .find(|(part, _)| *part == id)
            .map(|(_, s)| *s)
            .unwrap_or_default()
    };
    if drawing == Drawing::Pad {
        for (trigger, arrow) in [("lt", "seta-lt"), ("rt", "seta-rt")] {
            if !state(trigger).used {
                edit(&mut svg, trigger, |t| {
                    set_attr(t, "stroke-dasharray", "9 7")
                });
                edit(&mut svg, arrow, |t| set_attr(t, "display", "none"));
            }
        }
    }
    for (id, s) in parts {
        if s.used {
            edit(&mut svg, id, |t| set_attr(t, "fill", NEUTRAL_ACCENT));
        }
        if s.focus {
            edit(&mut svg, id, |t| {
                let width = attr_f32(t, "stroke-width").unwrap_or(4.0) * 1.7;
                set_attr(t, "stroke-width", &format!("{width:.1}"))
            });
        }
    }
    // Em dois passos, para uma cor da paleta igual a outra neutra não ser trocada de novo.
    let colors = [
        (NEUTRAL_OUTLINE, hex(p.text)),
        (NEUTRAL_INNER, hex(inner_line_color(p))),
        (NEUTRAL_FILL, hex(p.surface)),
        (NEUTRAL_ACCENT, hex(p.accent)),
    ];
    for (i, (neutral, _)) in colors.iter().enumerate() {
        svg = svg.replace(neutral, &format!("@cor{i}@"));
    }
    for (i, (_, color)) in colors.iter().enumerate() {
        svg = svg.replace(&format!("@cor{i}@"), color);
    }
    svg
}

/// A peça do controle de um botão (código evdev); os genéricos não têm peça.
pub fn pad_part(code: u16) -> Option<&'static str> {
    Some(match code {
        0x130 => "a",
        0x131 => "b",
        0x133 => "x",
        0x134 => "y",
        0x136 => "lb",
        0x137 => "rb",
        0x138 => "lt",
        0x139 => "rt",
        0x13a => "view",
        0x13b => "menu",
        0x13c => "guia",
        0x13d => "ls",
        0x13e => "rs",
        0x220..=0x223 => "dpad",
        _ => return None,
    })
}

/// Medidas de um desenho, tiradas do próprio SVG: o tamanho e a caixa de cada peça com id, em
/// unidades do desenho (0,0 no canto de cima à esquerda).
#[derive(Debug, Clone, Default)]
pub struct DrawingInfo {
    pub size: Vec2,
    parts: Vec<(String, Rect)>,
    /// Formas na ordem de pintura (a última fica por cima), para o clique acertar a peça que
    /// se vê: a caixa de LB cobre parte de LT, e o corpo cobre o pé dos dois.
    shapes: Vec<HitShape>,
}

/// Uma forma do desenho: a peça dela (`None` nas que não são botões, como o corpo), os
/// contornos já achatados em polígonos e meia largura do traço.
#[derive(Debug, Clone, Default)]
struct HitShape {
    part: Option<&'static str>,
    polygons: Vec<Vec<Pos2>>,
    filled: bool,
    half_stroke: f32,
}

impl HitShape {
    fn contains(&self, at: Pos2) -> bool {
        let edges = || {
            self.polygons.iter().flat_map(|poly| {
                poly.iter()
                    .zip(poly.iter().cycle().skip(1))
                    .take(poly.len())
            })
        };
        // Regra do não-zero (a do SVG por padrão) para o preenchimento.
        if self.filled {
            let mut winding = 0;
            for (a, b) in edges() {
                let cross = (b.x - a.x) * (at.y - a.y) - (at.x - a.x) * (b.y - a.y);
                if a.y <= at.y && b.y > at.y && cross > 0.0 {
                    winding += 1;
                } else if a.y > at.y && b.y <= at.y && cross < 0.0 {
                    winding -= 1;
                }
            }
            if winding != 0 {
                return true;
            }
        }
        self.half_stroke > 0.0
            && edges().any(|(a, b)| segment_distance(at, *a, *b) <= self.half_stroke)
    }
}

fn segment_distance(at: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 {
        ((at - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    at.distance(a + ab * t)
}

/// Polígonos de um caminho (curvas achatadas em 12 trechos), na transformação dada.
fn flatten(
    path: &resvg::usvg::tiny_skia_path::Path,
    ts: resvg::tiny_skia::Transform,
) -> Vec<Vec<Pos2>> {
    use resvg::usvg::tiny_skia_path::PathSegment;
    const STEPS: usize = 12;
    let Some(path) = path.clone().transform(ts) else {
        return Vec::new();
    };
    let point = |p: resvg::usvg::tiny_skia_path::Point| Pos2::new(p.x, p.y);
    let mut polygons: Vec<Vec<Pos2>> = Vec::new();
    let mut current: Vec<Pos2> = Vec::new();
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                if current.len() > 1 {
                    polygons.push(std::mem::take(&mut current));
                }
                current = vec![point(p)];
            }
            PathSegment::LineTo(p) => current.push(point(p)),
            PathSegment::QuadTo(c, p) => {
                let start = current.last().copied().unwrap_or(point(c));
                let (c, end) = (point(c), point(p));
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    current.push(Pos2::new(
                        u * u * start.x + 2.0 * u * t * c.x + t * t * end.x,
                        u * u * start.y + 2.0 * u * t * c.y + t * t * end.y,
                    ));
                }
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let start = current.last().copied().unwrap_or(point(c1));
                let (c1, c2, end) = (point(c1), point(c2), point(p));
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    current.push(Pos2::new(
                        a * start.x + b * c1.x + c * c2.x + d * end.x,
                        a * start.y + b * c1.y + c * c2.y + d * end.y,
                    ));
                }
            }
            PathSegment::Close => {
                if current.len() > 1 {
                    polygons.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if current.len() > 1 {
        polygons.push(current);
    }
    polygons
}

/// As formas visíveis do desenho, na ordem de pintura.
fn hit_shapes(group: &resvg::usvg::Group, ids: &[&'static str], out: &mut Vec<HitShape>) {
    for node in group.children() {
        match node {
            resvg::usvg::Node::Group(g) => hit_shapes(g, ids, out),
            resvg::usvg::Node::Path(path) if path.is_visible() => {
                let filled = path.fill().is_some();
                let half_stroke = path.stroke().map_or(0.0, |s| s.width().get() / 2.0);
                if !filled && half_stroke <= 0.0 {
                    continue;
                }
                out.push(HitShape {
                    part: ids.iter().copied().find(|id| *id == path.id()),
                    polygons: flatten(path.data(), path.abs_transform()),
                    filled,
                    half_stroke,
                });
            }
            _ => {}
        }
    }
}

/// O botão do controle que se vê em `at` (unidades do desenho, como [`DrawingInfo::part`]):
/// a peça de cima que contém o ponto, contando o traço. `None` sobre o corpo e fora do desenho.
pub fn pad_part_at(at: Pos2) -> Option<&'static str> {
    drawing_info(Drawing::Pad)
        .shapes
        .iter()
        .rev()
        .find(|shape| shape.contains(at))
        .and_then(|shape| shape.part)
}

impl DrawingInfo {
    pub fn part(&self, id: &str) -> Option<Rect> {
        self.parts
            .iter()
            .find(|(part, _)| part == id)
            .map(|(_, rect)| *rect)
    }
}

/// Ids das peças medidas de cada desenho.
const MOUSE_PARTS: &[&str] = &["corpo", "botao-frente", "botao-tras", "seta"];
const PAD_PARTS: &[&str] = &[
    "corpo", "lt", "rt", "lb", "rb", "dpad", "a", "b", "x", "y", "view", "menu", "guia", "ls", "rs",
];

fn parse_tree(svg: &str) -> Option<resvg::usvg::Tree> {
    resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()
}

fn measure(drawing: Drawing) -> DrawingInfo {
    let Some(tree) = parse_tree(drawing.source()) else {
        return DrawingInfo::default();
    };
    let ids = match drawing {
        Drawing::Mouse => MOUSE_PARTS,
        Drawing::Pad => PAD_PARTS,
    };
    let parts = ids
        .iter()
        .filter_map(|id| {
            let b = tree.node_by_id(id)?.abs_bounding_box();
            Some((
                (*id).to_owned(),
                Rect::from_min_max(
                    Pos2::new(b.left(), b.top()),
                    Pos2::new(b.right(), b.bottom()),
                ),
            ))
        })
        .collect();
    let mut shapes = Vec::new();
    if drawing == Drawing::Pad {
        hit_shapes(tree.root(), PAD_BUTTON_PARTS, &mut shapes);
    }
    DrawingInfo {
        size: Vec2::new(tree.size().width(), tree.size().height()),
        parts,
        shapes,
    }
}

/// Medidas do desenho, calculadas uma vez.
pub fn drawing_info(drawing: Drawing) -> &'static DrawingInfo {
    static MOUSE: std::sync::OnceLock<DrawingInfo> = std::sync::OnceLock::new();
    static PAD: std::sync::OnceLock<DrawingInfo> = std::sync::OnceLock::new();
    match drawing {
        Drawing::Mouse => MOUSE.get_or_init(|| measure(Drawing::Mouse)),
        Drawing::Pad => PAD.get_or_init(|| measure(Drawing::Pad)),
    }
}

/// Rasteriza o SVG em `size` pixels (o desenho estica para caber, mantendo a proporção).
pub fn rasterize(svg: &str, size: [usize; 2]) -> Option<egui::ColorImage> {
    let tree = parse_tree(svg)?;
    let [w, h] = size;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(u32::try_from(w).ok()?, u32::try_from(h).ok()?)?;
    let scale = (w as f32 / tree.size().width()).min(h as f32 / tree.size().height());
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        size,
        pixmap.data(),
    ))
}

/// Texturas de um desenho, por chave de (paleta, estados das peças, pixels). Fica atrás de um
/// `Arc` nos dados do egui: ler o cache copia só o ponteiro, não o mapa.
#[derive(Default)]
struct DrawingCache {
    textures: std::collections::HashMap<u64, egui::TextureHandle>,
    /// SVGs montados e rasterizações feitas (para os testes conferirem os acertos).
    builds: usize,
    rasters: usize,
}

type SharedDrawingCache = std::sync::Arc<std::sync::Mutex<DrawingCache>>;

fn drawing_cache(ctx: &egui::Context, drawing: Drawing) -> SharedDrawingCache {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<SharedDrawingCache>(egui::Id::unique((
            "toolbox-drawing",
            drawing,
        )))
        .clone()
    })
}

#[cfg(test)]
fn drawing_cache_stats(ctx: &egui::Context, drawing: Drawing) -> (usize, usize) {
    let cache = drawing_cache(ctx, drawing);
    let cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (cache.builds, cache.rasters)
}

/// Pixels da textura para `rect`: a largura sobe ao próximo múltiplo de 32 px e a altura segue
/// a proporção do desenho. Redimensionar a janela pixel a pixel reaproveita a mesma textura
/// (o egui a estica um pouco) em vez de rasterizar a cada quadro.
fn texture_size(drawing: Drawing, rect: Rect, ppp: f32) -> [usize; 2] {
    const STEP: f32 = 32.0;
    let info = drawing_info(drawing);
    let w = ((rect.width() * ppp / STEP).ceil() * STEP).max(STEP);
    let h = (w * info.size.y / info.size.x.max(1.0)).round().max(1.0);
    [w as usize, h as usize]
}

/// Textura do desenho já recolorido. A chave é barata (cores da paleta, estados e pixels): no
/// acerto, nada de montar o SVG; ele só é montado e rasterizado quando algo disso muda.
fn drawing_texture(
    ctx: &egui::Context,
    drawing: Drawing,
    p: &WindowPalette,
    parts: &[(&str, PartState)],
    size: [usize; 2],
) -> Option<egui::TextureHandle> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (drawing, [p.text, p.muted, p.surface, p.accent], parts, size).hash(&mut hasher);
    let key = hasher.finish();
    let cache = drawing_cache(ctx, drawing);
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(texture) = cache.textures.get(&key) {
        return Some(texture.clone());
    }
    let svg = styled_svg(drawing, p, parts);
    cache.builds += 1;
    let image = rasterize(&svg, size)?;
    cache.rasters += 1;
    let texture = ctx.load_texture(
        format!("toolbox-drawing-{key:x}"),
        image,
        egui::TextureOptions::LINEAR,
    );
    // Poucas combinações por desenho; acima disso, recomeça.
    if cache.textures.len() >= 24 {
        cache.textures.clear();
    }
    cache.textures.insert(key, texture.clone());
    Some(texture)
}

/// Encaixa o desenho em `area` (centrado, na proporção) e devolve o retângulo dele.
pub fn fit_drawing(drawing: Drawing, area: Rect) -> Rect {
    let size = drawing_info(drawing).size;
    if size.x <= 0.0 || size.y <= 0.0 {
        return area;
    }
    let scale = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * scale)
}

/// Caixa da peça `id` na tela, com o desenho ocupando `rect`.
pub fn part_rect(drawing: Drawing, rect: Rect, id: &str) -> Option<Rect> {
    let info = drawing_info(drawing);
    let part = info.part(id)?;
    let scale = rect.width() / info.size.x.max(1.0);
    Some(Rect::from_min_max(
        rect.min + part.min.to_vec2() * scale,
        rect.min + part.max.to_vec2() * scale,
    ))
}

/// Pinta o desenho em `rect` (já encaixado por [`fit_drawing`]) com as peças nos estados dados.
/// No controle, as letras de A, B, X e Y vêm por cima, na fonte da janela.
pub fn paint_drawing(ui: &egui::Ui, drawing: Drawing, rect: Rect, parts: &[(&str, PartState)]) {
    let p = window_style::current();
    let ppp = ui.ctx().pixels_per_point();
    let size = texture_size(drawing, rect, ppp);
    if let Some(texture) = drawing_texture(ui.ctx(), drawing, &p, parts, size) {
        ui.painter().image(
            texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    if drawing == Drawing::Pad {
        let scale = rect.width() / drawing_info(drawing).size.x.max(1.0);
        for id in ["a", "b", "x", "y"] {
            let Some(at) = part_rect(drawing, rect, id) else {
                continue;
            };
            let used = parts.iter().any(|(part, s)| *part == id && s.used);
            paint_letter(ui.painter(), at.center(), id, 26.0 * scale, used, &p);
        }
    }
}

fn paint_letter(
    painter: &egui::Painter,
    at: Pos2,
    id: &str,
    size: f32,
    used: bool,
    p: &WindowPalette,
) {
    let ink = if used { p.accent_text } else { p.text };
    let mut fmt = egui::TextFormat::simple(FontId::proportional(size.max(7.0)), ink);
    fmt.coords = egui::epaint::text::VariationCoords::new([("wght", 800.0)]);
    let galley = painter.layout_job(egui::text::LayoutJob::single_section(
        id.to_ascii_uppercase(),
        fmt,
    ));
    painter.galley(at - galley.size() / 2.0, galley, ink);
}

/// Peças do controle que se pode apontar (todas menos o corpo).
const PAD_BUTTON_PARTS: &[&str] = &[
    "lt", "rt", "lb", "rb", "dpad", "a", "b", "x", "y", "view", "menu", "guia", "ls", "rs",
];

/// O botão (código evdev) de uma peça do controle; o D-pad responde pelo ↑.
pub fn part_code(id: &str) -> Option<u16> {
    (0x130..=0x13e)
        .chain(std::iter::once(0x220))
        .find(|&code| pad_part(code) == Some(id))
}

/// Uma ficha de chamada do desenho do controle: o botão e o que ele faz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PadCallout {
    pub code: u16,
    pub tag: String,
    pub text: String,
}

/// Onde fica cada chamada: a linha (do botão até a ficha) e a ficha.
#[derive(Debug, Clone, PartialEq)]
pub struct CalloutPlace {
    /// Índice em `anchors`.
    pub index: usize,
    /// Coluna da esquerda (botões da metade esquerda do desenho).
    pub left: bool,
    pub line: Vec<Pos2>,
    pub chip: Rect,
}

const CHIP_H: f32 = 26.0;
const CHIP_GAP: f32 = 6.0;
const LANE: f32 = 5.0;

/// Fichas em duas colunas abaixo do desenho: a da esquerda para os botões da metade esquerda,
/// a da direita para os outros. Cada linha sai do botão para a borda (um trilho por linha),
/// desce e entra na ficha. Botão mais alto usa o trilho mais de fora e a ficha mais de baixo:
/// assim as linhas de um lado nunca se cruzam.
pub fn callout_layout(anchors: &[Pos2], area: Rect, drawing: Rect) -> Vec<CalloutPlace> {
    let mut places = Vec::with_capacity(anchors.len());
    for left in [true, false] {
        let mut side: Vec<usize> = (0..anchors.len())
            .filter(|&i| (anchors[i].x < drawing.center().x) == left)
            .collect();
        side.sort_by(|&a, &b| anchors[a].y.total_cmp(&anchors[b].y));
        let n = side.len();
        let lanes = 3.0 + n as f32 * LANE + 4.0;
        let (from, to) = if left {
            (area.left() + lanes, area.center().x - 4.0)
        } else {
            (area.center().x + 4.0, area.right() - lanes)
        };
        for (k, &i) in side.iter().enumerate() {
            let lane = if left {
                area.left() + 3.0 + k as f32 * LANE
            } else {
                area.right() - 3.0 - k as f32 * LANE
            };
            let row = (n - 1 - k) as f32;
            let top = drawing.bottom() + 8.0 + row * (CHIP_H + CHIP_GAP);
            let chip =
                Rect::from_min_max(Pos2::new(from, top), Pos2::new(to.max(from), top + CHIP_H));
            let anchor = anchors[i];
            let entry = if left { chip.left() } else { chip.right() };
            places.push(CalloutPlace {
                index: i,
                left,
                line: vec![
                    anchor,
                    Pos2::new(lane, anchor.y),
                    Pos2::new(lane, chip.center().y),
                    Pos2::new(entry, chip.center().y),
                ],
                chip,
            });
        }
    }
    places.sort_by_key(|p| p.index);
    places
}

/// As outras peças do controle (caixas com folga), por trás das quais a linha de chamada de
/// `own` passa: a linha some sobre elas, para não parecer ligada a outro botão.
pub fn callout_obstacles(drawing: Rect, own: &str) -> Vec<Rect> {
    PAD_BUTTON_PARTS
        .iter()
        .filter(|id| **id != own)
        .filter_map(|id| part_rect(Drawing::Pad, drawing, id))
        .map(|r| r.expand(2.0))
        .collect()
}

/// Os trechos visíveis da linha `line`: tudo menos o que passa dentro de `obstacles`.
pub fn visible_line_pieces(line: &[Pos2], obstacles: &[Rect]) -> Vec<[Pos2; 2]> {
    let mut pieces = Vec::new();
    for pair in line.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        // Faixas [t0, t1] do trecho dentro de cada obstáculo (Liang–Barsky).
        let mut hidden: Vec<(f32, f32)> = obstacles
            .iter()
            .filter_map(|r| {
                let d = b - a;
                let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
                for (p, q) in [
                    (-d.x, a.x - r.left()),
                    (d.x, r.right() - a.x),
                    (-d.y, a.y - r.top()),
                    (d.y, r.bottom() - a.y),
                ] {
                    if p == 0.0 {
                        if q < 0.0 {
                            return None;
                        }
                    } else {
                        let t = q / p;
                        if p < 0.0 {
                            t0 = t0.max(t);
                        } else {
                            t1 = t1.min(t);
                        }
                    }
                }
                (t0 < t1).then_some((t0, t1))
            })
            .collect();
        hidden.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut from = 0.0_f32;
        for (t0, t1) in hidden {
            if t0 > from {
                pieces.push([a.lerp(b, from), a.lerp(b, t0)]);
            }
            from = from.max(t1);
        }
        if from < 1.0 {
            pieces.push([a.lerp(b, from), b]);
        }
    }
    pieces
}

/// O que aconteceu no desenho do controle neste quadro.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadDrawingResponse {
    /// Botão sob o ponteiro (no desenho ou numa ficha).
    pub hovered: Option<u16>,
    /// Botão clicado (no desenho ou numa ficha).
    pub clicked: Option<u16>,
}

/// O controle (`assets/controle.svg`) com os botões das chamadas no destaque, o botão em
/// `focus` com contorno mais grosso, e uma linha de cada botão em uso até a ficha dele. Botões
/// sem peça no desenho (os genéricos, como `BTN_TRIGGER_HAPPY1`) ganham ficha sem linha, em
/// "Outros botões". O clique acerta a peça que se vê (a forma, não a caixa).
pub fn controller_drawing(
    ui: &mut egui::Ui,
    callouts: &[PadCallout],
    focus: Option<u16>,
) -> PadDrawingResponse {
    let p = window_style::current();
    let info = drawing_info(Drawing::Pad);
    let shown: Vec<(&PadCallout, &str)> = callouts
        .iter()
        .filter_map(|c| pad_part(c.code).map(|id| (c, id)))
        .collect();
    let others: Vec<&PadCallout> = callouts
        .iter()
        .filter(|c| pad_part(c.code).is_none())
        .collect();
    let half = info.size.x / 2.0;
    let left_count = shown
        .iter()
        .filter(|(_, id)| info.part(id).is_some_and(|r| r.center().x < half))
        .count();
    let right_count = shown.len() - left_count;
    // Na coluna larga (janela estreita, tudo empilhado), as fichas ficam perto do desenho.
    let width = ui.available_width().clamp(200.0, 560.0);
    let margin = |n: usize| 3.0 + n as f32 * LANE + 6.0;
    let drawing_w = (width - margin(left_count) - margin(right_count)).clamp(120.0, 340.0);
    let drawing_h = drawing_w * info.size.y / info.size.x.max(1.0);
    let rows = left_count.max(right_count) as f32;
    let columns_h = if rows > 0.0 {
        8.0 + rows * (CHIP_H + CHIP_GAP)
    } else {
        0.0
    };
    const OTHERS_TITLE_H: f32 = 22.0;
    let others_h = if others.is_empty() {
        0.0
    } else {
        OTHERS_TITLE_H + others.len() as f32 * (CHIP_H + CHIP_GAP)
    };
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width, drawing_h + columns_h + others_h),
        Sense::hover(),
    );
    let inner_left = rect.left() + margin(left_count);
    let inner_right = rect.right() - margin(right_count);
    let drawing = Rect::from_center_size(
        Pos2::new(
            (inner_left + inner_right) / 2.0,
            rect.top() + drawing_h / 2.0,
        ),
        Vec2::new(drawing_w, drawing_h),
    );

    let names = callouts
        .iter()
        .map(|c| c.tag.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    ui.interact(
        drawing,
        ui.make_persistent_id("pad-drawing"),
        Sense::hover(),
    )
    .widget_info(|| {
        egui::WidgetInfo::labeled(
            Role::Image,
            true,
            format!("Controle com os botões em uso destacados: {names}"),
        )
    });

    // A peça que se vê sob um ponto da tela (a de cima, pela forma).
    let scale = drawing.width() / info.size.x.max(1.0);
    let part_under = |at: Pos2| pad_part_at(((at - drawing.min) / scale).to_pos2());
    let mut out = PadDrawingResponse::default();
    if ui.rect_contains_pointer(drawing)
        && let Some(at) = ui.ctx().pointer_hover_pos()
    {
        out.hovered = part_under(at).and_then(part_code);
    }
    let callout_of = |id: &str| shown.iter().find(|(_, part)| *part == id).map(|(c, _)| *c);
    for id in PAD_BUTTON_PARTS {
        let Some(part) = part_rect(Drawing::Pad, drawing, id) else {
            continue;
        };
        // As caixas se sobrepõem (LB cobre a borda de LT): elas só servem para receber o clique
        // e para a acessibilidade; quem decide a peça é a forma sob o ponteiro.
        let response = ui.interact(
            part,
            ui.make_persistent_id(("pad-part", *id)),
            Sense::click(),
        );
        if let Some(callout) = callout_of(id) {
            let label = format!("Botão {} · {}", callout.tag, callout.text);
            response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &label));
        }
        if response.clicked() {
            let target = match response.interact_pointer_pos() {
                Some(at) => part_under(at),
                None => Some(*id),
            };
            out.clicked = target.and_then(callout_of).map(|c| c.code);
        }
    }
    if out
        .hovered
        .is_some_and(|code| pad_part(code).and_then(callout_of).is_some())
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let anchors: Vec<Pos2> = shown
        .iter()
        .map(|(_, id)| {
            let r = part_rect(Drawing::Pad, drawing, id).unwrap_or(drawing);
            if r.center().x < drawing.center().x {
                r.left_center()
            } else {
                r.right_center()
            }
        })
        .collect();
    let places = callout_layout(&anchors, rect, drawing);
    let mut chips: Vec<(Rect, &PadCallout)> = places
        .iter()
        .map(|place| (place.chip, shown[place.index].0))
        .collect();
    let others_top = drawing.bottom() + columns_h + OTHERS_TITLE_H;
    for (i, callout) in others.iter().enumerate() {
        let top = others_top + i as f32 * (CHIP_H + CHIP_GAP);
        chips.push((
            Rect::from_min_max(
                Pos2::new(rect.left() + 4.0, top),
                Pos2::new(rect.right() - 4.0, top + CHIP_H),
            ),
            callout,
        ));
    }

    // Fichas (registradas depois das peças; não se sobrepõem a elas).
    let mut chip_hovered = Vec::with_capacity(chips.len());
    for (chip, callout) in &chips {
        let response = ui.interact(
            *chip,
            ui.make_persistent_id(("pad-callout", callout.code)),
            Sense::click(),
        );
        let label = format!("{} · {}", callout.tag, callout.text);
        response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &label));
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(&label);
        if response.hovered() {
            out.hovered = Some(callout.code);
        }
        if response.clicked() {
            out.clicked = Some(callout.code);
        }
        chip_hovered.push(response.hovered());
    }

    let lit = |code: u16| out.hovered.or(focus) == Some(code);
    let states: Vec<(&str, PartState)> = shown
        .iter()
        .map(|(c, id)| {
            (
                *id,
                PartState {
                    used: true,
                    focus: lit(c.code),
                },
            )
        })
        .chain(
            out.hovered
                .or(focus)
                .and_then(pad_part)
                .filter(|id| !shown.iter().any(|(_, part)| part == id))
                .map(|id| {
                    (
                        id,
                        PartState {
                            used: false,
                            focus: true,
                        },
                    )
                }),
        )
        .collect();
    paint_drawing(ui, Drawing::Pad, drawing, &states);

    let painter = ui.painter();
    for place in &places {
        let (callout, id) = shown[place.index];
        let on = lit(callout.code);
        let color = if on { p.text } else { p.muted };
        let stroke = Stroke::new(if on { 1.6 } else { 1.0 }, color);
        // Passa por trás das outras peças: some sobre elas.
        for [a, b] in visible_line_pieces(&place.line, &callout_obstacles(drawing, id)) {
            painter.line_segment([a, b], stroke);
        }
        if let Some(&start) = place.line.first() {
            painter.circle_filled(start, 2.5, color);
        }
    }
    if !others.is_empty() {
        painter.text(
            Pos2::new(rect.left() + 4.0, others_top - 6.0),
            Align2::LEFT_BOTTOM,
            "Outros botões",
            FontId::proportional(11.0),
            p.muted,
        );
    }
    for ((chip, callout), hovered) in chips.iter().zip(chip_hovered) {
        paint_callout_chip(painter, *chip, callout, lit(callout.code), hovered, &p);
    }
    out
}

/// Ficha de uma chamada: selo do botão e o que ele faz.
fn paint_callout_chip(
    painter: &egui::Painter,
    chip: Rect,
    callout: &PadCallout,
    on: bool,
    hovered: bool,
    p: &WindowPalette,
) {
    painter.rect_filled(chip, CornerRadius::same(8), p.panel);
    if hovered {
        painter.rect_filled(chip, CornerRadius::same(8), window_style::hover_overlay(p));
    }
    painter.rect_stroke(
        chip,
        CornerRadius::same(8),
        Stroke::new(
            if on { 2.0 } else { 1.0 },
            if on { p.text } else { p.border },
        ),
        StrokeKind::Inside,
    );
    let badge = Badge {
        kind: BadgeKind::Pad,
        text: callout.tag.clone(),
        strong: true,
    };
    let size = badge_size(painter, &badge, true, 44.0);
    let badge_rect = Rect::from_min_size(
        Pos2::new(chip.left() + 5.0, chip.center().y - size.y / 2.0),
        size,
    );
    paint_badge(painter, badge_rect, &badge, true);
    let text_left = badge_rect.right() + 5.0;
    let fmt = egui::TextFormat::simple(FontId::proportional(11.0), p.text);
    let mut job = egui::text::LayoutJob::single_section(callout.text.clone(), fmt);
    job.wrap =
        egui::text::TextWrapping::truncate_at_width((chip.right() - 5.0 - text_left).max(10.0));
    let galley = painter.layout_job(job);
    painter.galley(
        Pos2::new(text_left, chip.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
}

// --- esqueletos (correções da revisão) ---

#[cfg(test)]
mod device_tests {
    use super::*;

    #[test]
    fn inside_pill_never_covers_a_neighbouring_slot() {
        // Geometria do anel da página com escala 0,86 (1280 px) e uma pílula larga.
        let (radius, slot_size, k) = (176.0, Vec2::new(104.0, 88.0), 0.86);
        let center = Pos2::new(400.0, 400.0);
        let slots: Vec<Rect> = (0..8)
            .map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                Rect::from_center_size(
                    center + Vec2::new(a.sin(), -a.cos()) * radius * k,
                    slot_size * k,
                )
            })
            .collect();
        let size = Vec2::new(140.0, 22.0);
        for (i, slot) in slots.iter().enumerate() {
            let pill = inside_pill_rect(*slot, i, size);
            assert!(
                pill.expand(7.0).intersects(*slot) && !pill.intersects(*slot),
                "vaga {i}: a pílula fica junto da própria gaveta, sem cobrir o texto dela"
            );
            for (j, other) in slots.iter().enumerate() {
                assert!(
                    i == j || !pill.intersects(*other),
                    "pílula da vaga {i} cobre a vaga {j}: {pill:?} {other:?}"
                );
            }
        }
    }

    #[test]
    fn side_badges_only_grow_up_to_the_ring_edge() {
        let bounds = Rect::from_min_max(Pos2::ZERO, Pos2::new(400.0, 400.0));
        let right = Rect::from_min_max(Pos2::new(300.0, 180.0), Pos2::new(350.0, 220.0));
        let left = Rect::from_min_max(Pos2::new(50.0, 180.0), Pos2::new(100.0, 220.0));
        assert_eq!(badge_room(right, 2, bounds, 6.0), 44.0);
        assert_eq!(badge_room(left, 6, bounds, 6.0), 44.0);
        // Selos em cima e embaixo têm a largura de sempre; o espaço nunca é menor que um selo.
        assert_eq!(badge_room(right, 0, bounds, 6.0), BADGE_MAX_W);
        let tight = Rect::from_min_max(Pos2::new(380.0, 180.0), Pos2::new(398.0, 220.0));
        assert_eq!(badge_room(tight, 2, bounds, 6.0), BADGE_H);
    }

    #[test]
    fn badges_sit_outside_the_slot_on_the_ring_side() {
        let slot = Rect::from_center_size(Pos2::new(100.0, 100.0), Vec2::new(100.0, 80.0));
        let size = Vec2::new(24.0, 50.0);
        for i in 0..8 {
            let group = Rect::from_min_size(badge_group_origin(slot, i, size, 6.0), size);
            assert!(!group.intersects(slot), "vaga {i}: {group:?}");
        }
        assert!(badge_group_origin(slot, 0, size, 6.0).y < slot.top());
        assert!(badge_group_origin(slot, 4, size, 6.0).y > slot.bottom());
        assert!(badge_group_origin(slot, 2, size, 6.0).x > slot.right());
        assert!(badge_group_origin(slot, 6, size, 6.0).x < slot.left());
        assert!(!badges_vertical(0) && !badges_vertical(4));
        assert!((1..4).chain(5..8).all(badges_vertical));
    }
}

#[cfg(test)]
mod drawing_tests {
    use super::*;
    use crate::window_style::{ADESIVO, TOOLBOX};

    fn tag<'a>(svg: &'a str, id: &str) -> &'a str {
        let at = svg
            .find(&format!("id=\"{id}\""))
            .unwrap_or_else(|| panic!("sem {id}"));
        let start = svg[..at].rfind('<').unwrap();
        let end = at + svg[at..].find('>').unwrap();
        &svg[start..=end]
    }

    #[test]
    fn styled_svg_swaps_the_neutral_colors_for_the_palette() {
        for p in [ADESIVO, TOOLBOX] {
            for drawing in [Drawing::Mouse, Drawing::Pad] {
                let svg = styled_svg(drawing, &p, &[]);
                for neutral in ["#1b2033", "#a3a8b3", "#f6f1e7", "#f2a93b"] {
                    let swapped = [p.text, p.surface, p.accent]
                        .iter()
                        .any(|c| hex(*c) == neutral);
                    assert!(swapped || !svg.contains(neutral), "{neutral} ficou");
                }
                assert!(svg.contains(&hex(p.text)) && svg.contains(&hex(p.surface)));
                assert!(!svg.contains("<text"), "as letras são do egui");
            }
        }
    }

    #[test]
    fn pad_parts_show_use_focus_and_trigger_state() {
        let p = ADESIVO;
        let used = PartState {
            used: true,
            focus: false,
        };
        let focus = PartState {
            used: false,
            focus: true,
        };
        let svg = styled_svg(Drawing::Pad, &p, &[("lt", used), ("a", focus)]);
        // Gatilho com atalho: cheio no destaque, com a seta; sem atalho: tracejado, sem seta.
        assert!(tag(&svg, "lt").contains(&format!("fill=\"{}\"", hex(p.accent))));
        assert!(!tag(&svg, "lt").contains("stroke-dasharray"));
        assert!(!tag(&svg, "seta-lt").contains("display=\"none\""));
        assert!(tag(&svg, "rt").contains("stroke-dasharray"));
        assert!(tag(&svg, "seta-rt").contains("display=\"none\""));
        // Em foco: contorno mais grosso que o original (4,5).
        let width: f32 = tag(&svg, "a")
            .split("stroke-width=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap()
            .parse()
            .unwrap();
        assert!(width > 6.0, "{width}");
        assert!(tag(&svg, "a").contains(&format!("fill=\"{}\"", hex(p.surface))));
        // O mouse: a seta dos laterais está sempre lá.
        let mouse = styled_svg(Drawing::Mouse, &p, &[]);
        assert!(!tag(&mouse, "seta").contains("display=\"none\""));
    }

    #[test]
    fn pad_codes_map_to_the_drawing_parts() {
        let parts = [
            (0x130, "a"),
            (0x131, "b"),
            (0x133, "x"),
            (0x134, "y"),
            (0x136, "lb"),
            (0x137, "rb"),
            (0x138, "lt"),
            (0x139, "rt"),
            (0x13a, "view"),
            (0x13b, "menu"),
            (0x13c, "guia"),
            (0x13d, "ls"),
            (0x13e, "rs"),
            (0x220, "dpad"),
            (0x223, "dpad"),
        ];
        for (code, id) in parts {
            assert_eq!(pad_part(code), Some(id), "{code:#x}");
        }
        assert_eq!(pad_part(0x2c0), None);
    }

    #[test]
    fn drawing_layout_comes_from_the_svg() {
        let pad = drawing_info(Drawing::Pad);
        assert_eq!(pad.size, Vec2::new(820.0, 560.0));
        let part =
            |info: &DrawingInfo, id: &str| info.part(id).unwrap_or_else(|| panic!("sem {id}"));
        assert!(part(pad, "lt").center().x < part(pad, "rt").center().x);
        assert!(part(pad, "y").center().y < part(pad, "a").center().y);
        assert!(part(pad, "a").width() > 40.0 && part(pad, "a").width() < 60.0);
        for id in [
            "lb", "rb", "dpad", "view", "menu", "guia", "ls", "rs", "x", "b",
        ] {
            assert!(Rect::from_min_size(Pos2::ZERO, pad.size).contains_rect(part(pad, id)));
        }
        let mouse = drawing_info(Drawing::Mouse);
        assert_eq!(mouse.size, Vec2::new(370.0, 460.0));
        let front = part(mouse, "botao-frente");
        let back = part(mouse, "botao-tras");
        assert!(front.center().y < back.center().y);
        assert!(front.right() < part(mouse, "corpo").center().x);
        assert!(front.height() > 30.0, "{front:?}");
    }

    #[test]
    fn rasterized_drawing_uses_the_palette_in_light_and_dark() {
        for p in [ADESIVO, TOOLBOX] {
            let used = PartState {
                used: true,
                focus: false,
            };
            let svg = styled_svg(Drawing::Pad, &p, &[("a", used)]);
            let info = drawing_info(Drawing::Pad);
            let image = rasterize(&svg, [410, 280]).expect("rasteriza");
            assert_eq!(image.resolution(), [410, 280]);
            let pixel = |at: Pos2| {
                let (x, y) = ((at.x * 0.5) as usize, (at.y * 0.5) as usize);
                image.pixels()[y * 410 + x]
            };
            let near = |a: Color32, b: Color32| {
                a.r().abs_diff(b.r()) < 6 && a.g().abs_diff(b.g()) < 6 && a.b().abs_diff(b.b()) < 6
            };
            let a = info.part("a").unwrap();
            // Meio caminho entre a letra (que o egui desenha) e a borda do botão.
            let fill = pixel(a.center() + Vec2::new(0.0, a.height() * 0.3));
            assert!(near(fill, p.accent), "{fill:?} {:?}", p.accent);
            let body = info.part("corpo").unwrap();
            // Pega do corpo à esquerda do D-pad, longe de linhas e botões.
            let surface = pixel(Pos2::new(body.left() + 60.0, body.center().y));
            assert!(near(surface, p.surface), "{surface:?} {:?}", p.surface);
        }
    }
}

#[cfg(test)]
mod callout_tests {
    use super::*;

    fn cross(a: (Pos2, Pos2), b: (Pos2, Pos2)) -> bool {
        let orient =
            |p: Pos2, q: Pos2, r: Pos2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
        let (d1, d2) = (orient(b.0, b.1, a.0), orient(b.0, b.1, a.1));
        let (d3, d4) = (orient(a.0, a.1, b.0), orient(a.0, a.1, b.1));
        d1 * d2 < 0.0 && d3 * d4 < 0.0
    }

    #[test]
    fn callouts_go_to_both_sides_without_crossing() {
        let area = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(320.0, 600.0));
        let drawing = Rect::from_min_size(Pos2::new(40.0, 10.0), Vec2::new(260.0, 178.0));
        // Gatilho, bumper, D-pad e analógico à esquerda; Y, A e View e Menu dos dois lados.
        let anchors = [
            Pos2::new(90.0, 30.0),
            Pos2::new(80.0, 45.0),
            Pos2::new(95.0, 90.0),
            Pos2::new(130.0, 120.0),
            Pos2::new(240.0, 60.0),
            Pos2::new(240.0, 100.0),
            Pos2::new(150.0, 70.0),
            Pos2::new(190.0, 70.0),
        ];
        let places = callout_layout(&anchors, area, drawing);
        assert_eq!(places.len(), anchors.len());
        let left = places.iter().filter(|p| p.left).count();
        assert_eq!(
            left, 5,
            "metade esquerda do desenho vai para a coluna esquerda"
        );
        for (i, a) in places.iter().enumerate() {
            // As fichas ficam abaixo do desenho, dentro da área, do lado certo.
            assert!(a.chip.top() >= drawing.bottom() && area.contains_rect(a.chip));
            assert_eq!(a.left, a.chip.center().x < area.center().x);
            for b in &places[i + 1..] {
                assert!(!a.chip.intersects(b.chip), "fichas sobrepostas");
                for sa in a.line.windows(2) {
                    for sb in b.line.windows(2) {
                        assert!(
                            !cross((sa[0], sa[1]), (sb[0], sb[1])),
                            "linhas {} e {} se cruzam",
                            a.index,
                            b.index
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod review_fix_tests {
    use super::*;
    use crate::window_style::{ADESIVO, BEGE, COMANDO, JELLYKIT, NOTURNO, TOOLBOX};

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    /// Roda um quadro com as fontes da janela e entrega um pintor.
    fn with_painter(f: impl FnOnce(&egui::Painter)) {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        let mut f = Some(f);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if let Some(f) = f.take() {
                f(ui.painter());
            }
        });
        out.textures_delta.clear();
    }

    #[test]
    fn faded_badges_stay_readable() {
        for p in [ADESIVO, TOOLBOX, COMANDO, NOTURNO, JELLYKIT, BEGE] {
            for kind in [BadgeKind::Key, BadgeKind::Pad] {
                let faded = Badge {
                    kind,
                    text: "X".into(),
                    strong: false,
                };
                let strong = Badge {
                    strong: true,
                    ..faded.clone()
                };
                let (f, s) = (badge_colors(&faded, &p), badge_colors(&strong, &p));
                assert_eq!(f.ink.a(), 255, "texto sem transparência");
                assert!(
                    contrast(f.ink, f.fill) >= 4.5,
                    "{kind:?} dark={}: texto {:.2}:1",
                    p.dark,
                    contrast(f.ink, f.fill)
                );
                assert!(
                    contrast(f.border, p.panel) >= 3.0,
                    "{kind:?} dark={}: contorno {:.2}:1",
                    p.dark,
                    contrast(f.border, p.panel)
                );
                assert!(contrast(s.ink, s.fill) >= 4.5);
                // Muda de forma (vazado, contorno fino, sem sombra), não some.
                assert_ne!(f, s);
            }
        }
    }

    #[test]
    fn pad_hit_test_matches_the_painted_parts() {
        // Cada peça pintada com uma cor só dela; o pixel diz o que se vê em cada ponto.
        let ids: Vec<&str> = PAD_BUTTON_PARTS.iter().copied().chain(["corpo"]).collect();
        let color = |i: usize| Color32::from_rgb(10 + i as u8 * 13, 200 - i as u8 * 9, 77);
        let mut svg = PAD_SVG.to_owned();
        for (i, id) in ids.iter().enumerate() {
            let c = hex(color(i));
            edit(&mut svg, id, |t| {
                set_attr(&set_attr(t, "fill", &c), "stroke", &c)
            });
        }
        let info = drawing_info(Drawing::Pad);
        let [w, h] = [info.size.x as usize, info.size.y as usize];
        let image = rasterize(&svg, [w, h]).expect("rasteriza");
        let (mut checked, mut lt_under_lb) = (0, 0);
        let lb = info.part("lb").unwrap();
        for y in (1..h - 1).step_by(2) {
            for x in (1..w - 1).step_by(2) {
                let px = image.pixels()[y * w + x];
                // Só o meio de uma área de cor única: na borda, o antisserrilhado mistura cores.
                let same = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                    .iter()
                    .all(|&(nx, ny)| image.pixels()[ny * w + nx] == px);
                if !same {
                    continue;
                }
                let Some(i) = (0..ids.len()).find(|&i| px == color(i)) else {
                    continue;
                };
                let at = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                let want = (ids[i] != "corpo").then_some(ids[i]);
                assert_eq!(pad_part_at(at), want, "em {at:?}");
                checked += 1;
            }
        }
        // A faixa de LT que aparece dentro da caixa de LB é fina: varre pixel a pixel.
        let lt = color(0);
        for y in lb.top() as usize..lb.bottom() as usize {
            for x in lb.left() as usize..lb.right() as usize {
                let px = |dx: isize, dy: isize| {
                    image.pixels()[(y as isize + dy) as usize * w + (x as isize + dx) as usize]
                };
                let inner =
                    (px(-1, 0) == lt && px(1, 0) == lt) || (px(0, -1) == lt && px(0, 1) == lt);
                if px(0, 0) == lt && inner {
                    let at = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                    assert_eq!(pad_part_at(at), Some("lt"), "em {at:?}");
                    lt_under_lb += 1;
                }
            }
        }
        assert!(checked > 10_000, "{checked}");
        assert!(lt_under_lb > 0, "a borda de LT dentro da caixa de LB é LT");
    }

    #[test]
    fn callout_lines_pass_behind_other_buttons() {
        let info = drawing_info(Drawing::Pad);
        let drawing = Rect::from_min_size(Pos2::new(60.0, 0.0), info.size * 0.4);
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(460.0, 400.0));
        for own in ["x", "menu"] {
            let part = part_rect(Drawing::Pad, drawing, own).unwrap();
            let places = callout_layout(&[part.right_center()], area, drawing);
            let pieces = visible_line_pieces(&places[0].line, &callout_obstacles(drawing, own));
            assert!(!pieces.is_empty());
            assert_eq!(pieces.last().unwrap()[1], *places[0].line.last().unwrap());
            for other in PAD_BUTTON_PARTS.iter().filter(|id| **id != own) {
                let r = part_rect(Drawing::Pad, drawing, other).unwrap().shrink(0.5);
                for [a, b] in &pieces {
                    for t in 0..=20 {
                        let at = a.lerp(*b, t as f32 / 20.0);
                        assert!(!r.contains(at), "linha de {own} sobre {other} em {at:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn inside_pill_fits_the_panel_and_keeps_the_extra_count() {
        let long = |t: &str| Badge {
            kind: BadgeKind::Key,
            text: t.into(),
            strong: true,
        };
        let inside = Inside {
            badges: vec![
                long("Ctrl+Alt+Shift+Meta+F10"),
                long("Ctrl+Alt+Shift+Meta+F11"),
                long("Ctrl+Alt+Shift+Meta+F12"),
            ],
            extra: 1,
            tooltip: String::new(),
        };
        let bounds = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 600.0));
        with_painter(|painter| {
            // Vaga 0 perto da borda direita: a pílula não passa do painel.
            let slot = Rect::from_center_size(Pos2::new(420.0, 80.0), Vec2::new(90.0, 76.0));
            for (slot_rect, index) in [
                (slot, 0),
                (slot.translate(Vec2::new(-300.0, 0.0)), 0),
                (slot.translate(Vec2::new(60.0, 300.0)), 2),
                (slot.translate(Vec2::new(-300.0, 300.0)), 6),
            ] {
                let pill = inside_pill_layout(painter, slot_rect, index, &inside, bounds);
                assert!(bounds.contains_rect(pill), "vaga {index}: {pill:?}");
                assert!(!pill.intersects(slot_rect), "{pill:?}");
                let (badges, extra) = inside_pill_slots(painter, &inside, pill);
                assert_eq!(badges.len(), 3);
                let extra = extra.expect("+N");
                assert!(pill.contains_rect(extra), "+N dentro da pílula");
                assert!(badges.iter().all(|b| pill.contains_rect(*b)));
            }
        });
    }

    #[test]
    fn drawing_cache_hits_skip_rebuilding_and_resizes_reuse_the_texture() {
        let ctx = egui::Context::default();
        let parts = [(
            "a",
            PartState {
                used: true,
                focus: false,
            },
        )];
        for width in [400.0, 401.0, 403.0, 400.0, 402.5] {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, width * 0.68));
                paint_drawing(ui, Drawing::Pad, rect, &parts);
            });
            out.textures_delta.clear();
        }
        let stats = drawing_cache_stats(&ctx, Drawing::Pad);
        assert_eq!(stats, (1, 1), "(SVG montados, rasterizações)");
    }
}
