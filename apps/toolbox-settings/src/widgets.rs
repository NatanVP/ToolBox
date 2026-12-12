//! Controles próprios da janela, com a paleta compartilhada do quadro.
#![allow(dead_code)] // usado pelas Tasks 10 e 11

use std::ops::RangeInclusive;

use eframe::egui::{self, Align2, FontId, Response, Sense, Stroke, StrokeKind, Ui, Vec2};
use toolbox_core::Theme;

use crate::window_style;

fn font(ui: &Ui) -> FontId {
    egui::TextStyle::Body.resolve(ui.style())
}

fn hover_fill(fill: egui::Color32, background: egui::Color32) -> egui::Color32 {
    let [r, g, b, a] = fill.to_srgba_unmultiplied();
    let mix = |x: u8, y: u8| (x as f32 * 0.85 + y as f32 * 0.15).round() as u8;
    egui::Color32::from_rgba_unmultiplied(
        mix(r, background.r()),
        mix(g, background.g()),
        mix(b, background.b()),
        a,
    )
}

/// Anel de foco do teclado, por dentro ou por fora do retângulo do controle.
fn focus_ring(ui: &Ui, response: &Response, rect: egui::Rect, radius: f32, kind: StrokeKind) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius,
            window_style::focus_stroke(&window_style::current()),
            kind,
        );
    }
}

/// Folga entre o trilho dos segmentos e as opções.
const TRACK_PADDING: i8 = 3;

fn segment_width(ui: &Ui, label: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(label.into(), font.clone(), window_style::current().text)
        .size()
        .x
        + 20.0
}

fn segment_option(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let p = window_style::current();
    let font = font(ui);
    let width = segment_width(ui, label, &font);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let radius = (p.radius - f32::from(TRACK_PADDING)).max(0.0);
    if selected {
        ui.painter()
            .rect_filled(rect, radius, window_style::selected_overlay(&p));
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, radius, StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if selected { p.text } else { p.muted },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn button(ui: &mut Ui, text: &str, kind: u8, min_size: Vec2) -> Response {
    let p = window_style::current();
    let font = font(ui);
    let size = ui
        .painter()
        .layout_no_wrap(text.into(), font.clone(), p.text)
        .size()
        + Vec2::new(28.0, 16.0);
    let (rect, response) = ui.allocate_exact_size(size.max(min_size), Sense::click());
    let (fill, ink) = match kind {
        1 => (p.accent, p.accent_text),
        2 => (p.danger, egui::Color32::WHITE),
        _ => (p.surface, p.text),
    };
    if kind != 2
        && ui.is_enabled()
        && let Some(shadow) = p.primary_shadow
    {
        ui.painter().rect_filled(
            rect.translate(Vec2::new(shadow.offset[0] as f32, shadow.offset[1] as f32)),
            p.radius,
            shadow.color,
        );
    }
    ui.painter().rect(
        rect,
        p.radius,
        // Sobre o preenchimento colorido o realce de 6% some: ali a cor é puxada para o fundo.
        if response.hovered() && kind != 0 {
            hover_fill(fill, p.bg)
        } else {
            fill
        },
        Stroke::new(
            p.border_width,
            if kind == 1 {
                p.primary_border
            } else {
                p.border
            },
        ),
        StrokeKind::Inside,
    );
    if kind == 0 && response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, p.radius, StrokeKind::Outside);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, font, ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, 1, Vec2::ZERO)
}
pub fn secondary_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, 0, Vec2::ZERO)
}
pub fn danger_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, 2, Vec2::ZERO)
}

pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: &[(T, &str)],
) -> Response {
    segmented_in(ui, id, value, options, false)
}

/// [`segmented`] que quebra a linha quando as opções não cabem (listas longas, como as
/// formas do menu ou as operações de uma ação).
pub fn segmented_wrapped<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: &[(T, &str)],
) -> Response {
    segmented_in(ui, id, value, options, true)
}

fn segmented_in<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: &[(T, &str)],
    wrap: bool,
) -> Response {
    ui.push_id(id, |ui| {
        let row = |ui: &mut Ui| {
            let mut response = ui.allocate_response(Vec2::ZERO, Sense::hover());
            for (option, label) in options {
                let mut part = segment_option(ui, label, *value == *option);
                if part.clicked() && *value != *option {
                    *value = *option;
                    part.mark_changed();
                }
                part.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::RadioButton,
                        ui.is_enabled(),
                        *value == *option,
                        *label,
                    )
                });
                response |= part;
            }
            response
        };
        let p = window_style::current();
        egui::Frame::new()
            .fill(p.surface)
            .corner_radius(p.radius)
            .inner_margin(TRACK_PADDING)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                if wrap {
                    ui.horizontal_wrapped(row).inner
                } else {
                    ui.horizontal(row).inner
                }
            })
            .inner
    })
    .inner
}

/// Campo numérico próprio (sem o arrastar de série): aceita vírgula ou ponto e só troca o
/// valor quando o texto é um número válido (inteiro com `integer`). O texto em edição fica
/// guardado enquanto o campo tem foco. Devolve `true` quando o valor mudou.
pub fn number_field(ui: &mut Ui, id: impl egui::AsIdSalt, value: &mut f64, integer: bool) -> bool {
    let p = window_style::current();
    let id = ui.scope_id().with(id);
    let mut text = ui
        .data_mut(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| format_number(*value, integer));
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(id.with("edit"))
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(p.border_width, p.border))
                    .corner_radius(p.radius)
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .desired_width(90.0)
            .text_color(p.text),
    );
    let mut changed = false;
    if response.changed()
        && let Some(parsed) = parse_number(&text, integer)
        && parsed != *value
    {
        *value = parsed;
        changed = true;
    }
    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp(id, text));
    } else {
        ui.data_mut(|data| data.remove::<String>(id));
    }
    changed
}

fn format_number(value: f64, integer: bool) -> String {
    if integer {
        format!("{value:.0}")
    } else {
        value.to_string().replace('.', ",")
    }
}

fn parse_number(text: &str, integer: bool) -> Option<f64> {
    let value = text.trim().replace(',', ".").parse::<f64>().ok()?;
    (value.is_finite() && (!integer || value.fract() == 0.0)).then_some(value)
}

/// Interruptor de linha inteira: rótulo e dica quebram antes do botão, e a altura acompanha.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str, hint: Option<&str>) -> Response {
    let p = window_style::current();
    let width = ui.available_width();
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = (width - 60.0).max(20.0);
    job.append(label, 0.0, egui::TextFormat::simple(font(ui), p.text));
    if let Some(hint) = hint {
        let mut small = font(ui);
        small.size = 12.0;
        job.append("\n", 0.0, egui::TextFormat::simple(small.clone(), p.muted));
        job.append(hint, 0.0, egui::TextFormat::simple(small, p.muted));
    }
    let galley = ui.painter().layout_job(job);
    let height = (galley.size().y + 12.0).max(36.0);
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    // O realce e o anel sobram um pouco para os lados, sem deslocar o texto do alinhamento.
    let around = rect.expand2(Vec2::new(6.0, 0.0));
    if response.hovered() {
        ui.painter()
            .rect_filled(around, p.radius, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, around, p.radius, StrokeKind::Inside);
    let track = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 22.0, rect.center().y),
        Vec2::new(38.0, 22.0),
    );
    // Só pede repintura enquanto o botão desliza.
    let t = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    crate::widgets_shell::paint_switch(ui, track, t);
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, label)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn card_button(
    ui: &mut Ui,
    selected: bool,
    label: &str,
    add_contents: impl FnOnce(&mut Ui),
) -> Response {
    let p = window_style::current();
    let mut frame = egui::Frame::new()
        .fill(if selected { p.accent } else { p.surface })
        .stroke(Stroke::new(p.border_width, p.border))
        .corner_radius(p.radius_card)
        .shadow(if selected {
            p.primary_shadow.unwrap_or(egui::Shadow::NONE)
        } else {
            egui::Shadow::NONE
        })
        .inner_margin(12)
        .begin(ui);
    add_contents(&mut frame.content_ui);
    let area = frame.allocate_space(ui);
    // A alocação do quadro só aceita hover e limpa o próprio foco a cada passagem.
    let response = ui.interact(area.rect, area.id.with("card"), Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    if response.hovered() {
        frame.frame.fill = hover_fill(frame.frame.fill, p.text);
    }
    frame.paint(ui);
    focus_ring(ui, &response, area.rect, p.radius_card, StrokeKind::Inside);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn slider_with_chip(
    ui: &mut Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    chip: String,
) -> Response {
    let p = window_style::current();
    ui.horizontal(|ui| {
        let (rect, mut response) = ui.allocate_exact_size(
            Vec2::new((ui.available_width() - 80.0).max(80.0), 36.0),
            Sense::click_and_drag(),
        );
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
        let (start, end) = (*range.start(), *range.end());
        let span = end - start;
        if span.is_finite() && span > 0.0 {
            let old = *value;
            if let Some(pos) = response.interact_pointer_pos() {
                *value = start + ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * span;
                response.request_focus();
            }
            if response.has_focus() {
                let step = ui.input(|i| {
                    i.key_pressed(egui::Key::ArrowRight) as u8 as f32
                        - i.key_pressed(egui::Key::ArrowLeft) as u8 as f32
                });
                *value = (*value + step * span / 100.0).clamp(start, end);
            }
            if *value != old {
                response.mark_changed();
            }
        }
        response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), *value as f64, &chip));
        let t = if span > 0.0 {
            ((*value - start) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let center = egui::pos2(rect.left() + t * rect.width(), rect.center().y);
        ui.painter().line_segment(
            [rect.left_center(), rect.right_center()],
            Stroke::new(4.0, window_style::control_line(&p)),
        );
        ui.painter()
            .line_segment([rect.left_center(), center], Stroke::new(4.0, p.accent_ink));
        ui.painter().circle_filled(center, 7.0, p.accent);
        egui::Frame::new()
            .fill(p.surface_2)
            .corner_radius(p.radius)
            .inner_margin(6)
            .show(ui, |ui| {
                ui.label(egui::RichText::new(chip).color(p.text));
            });
        focus_ring(ui, &response, rect, p.radius, StrokeKind::Inside);
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}

/// Texto do chip de velocidade, com vírgula decimal: "0,50×".
pub fn speed_chip(speed: f32) -> String {
    format!("{speed:.2}×").replace('.', ",")
}

/// Onde `value` cai no trilho de `range`, de 0 a 1.
pub fn track_fraction(value: f32, range: &RangeInclusive<f32>) -> f32 {
    let span = range.end() - range.start();
    if span.is_finite() && span > 0.0 {
        ((value - range.start()) / span).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Legendas sob o trilho de [`slider_with_chip`] (`track` é a resposta dele): cada uma no
/// ponto do valor, com um traço no trilho; a primeira e a última encostam nas pontas.
pub fn slider_marks(
    ui: &mut Ui,
    track: egui::Rect,
    range: RangeInclusive<f32>,
    marks: &[(f32, &str)],
) {
    let p = window_style::current();
    let font = egui::TextStyle::Small.resolve(ui.style());
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    for (index, (value, label)) in marks.iter().enumerate() {
        let x = track.left() + track_fraction(*value, &range) * track.width();
        let align = if index == 0 {
            Align2::LEFT_TOP
        } else if index + 1 == marks.len() {
            Align2::RIGHT_TOP
        } else {
            ui.painter().line_segment(
                [
                    egui::pos2(x, track.center().y - 6.0),
                    egui::pos2(x, track.center().y + 6.0),
                ],
                Stroke::new(2.0, p.muted),
            );
            Align2::CENTER_TOP
        };
        ui.painter().text(
            egui::pos2(x, row.top()),
            align,
            *label,
            font.clone(),
            p.muted,
        );
    }
}

pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    let p = window_style::current();
    let response = egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(p.border_width, p.border))
        .corner_radius(p.radius)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(text)
                    .hint_text(hint)
                    .frame(egui::Frame::NONE)
                    .text_color(p.text)
                    .desired_width(ui.available_width()),
            )
        })
        .inner;
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::text_edit(ui.is_enabled(), text.as_str(), text.as_str(), hint);
        info.label = Some(hint.to_owned());
        info
    });
    response
}

pub fn theme_swatch(ui: &mut Ui, theme: &Theme, selected: bool) -> Response {
    card_button(ui, selected, &theme.title, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(84.0, 64.0), Sense::hover());
        let color = |c: &toolbox_core::theme::Rgba| {
            let [r, g, b] = c.rgb();
            egui::Color32::from_rgb(r, g, b)
        };
        ui.painter().rect_filled(
            rect,
            window_style::current().radius,
            color(&theme.palette.background),
        );
        for i in 0..8 {
            let angle = std::f32::consts::TAU * i as f32 / 8.0;
            let center = rect.center() + Vec2::angled(angle) * 21.0;
            ui.painter().rect_filled(
                egui::Rect::from_center_size(center, Vec2::new(18.0, 10.0)),
                6.0,
                color(&theme.palette.surface),
            );
        }
        ui.painter()
            .circle_filled(rect.center(), 5.0, color(&theme.palette.accent));
        ui.label(&theme.title);
    })
}

pub fn section(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui)) {
    let p = window_style::current();
    window_style::card_frame(&p)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(title.to_uppercase())
                    .size(14.0)
                    .strong()
                    .color(p.text),
            );
            ui.add_space(6.0);
            add_contents(ui);
        });
}

/// A busca leva ao bloco uma vez, sem filtrar o conteúdo da página.
pub fn scroll_anchor(anchor: &mut Option<String>, key: &str, response: &Response) {
    if anchor.as_deref().is_some_and(|target| target.contains(key)) {
        response.scroll_to_me(Some(egui::Align::Center));
        *anchor = None;
    }
}

/// Algo que se arrasta para mudar de lugar, com botões clicáveis dentro.
///
/// O `Ui::dnd_drag_source` do egui registra a área de arraste depois do conteúdo,
/// por cima dele, e o egui ignora o clique de um botão que está embaixo de uma área
/// que só sente arraste. Aqui o arraste fica no fundo do `Ui` (`UiBuilder::sense`),
/// então os botões de dentro recebem o clique e o resto da área arrasta.
/// O `id` precisa ser único na janela inteira e estável entre quadros.
pub fn drag_source<P, R>(
    ui: &mut Ui,
    id: egui::Id,
    payload: P,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R>
where
    P: std::any::Any + Send + Sync,
{
    let builder = egui::UiBuilder::new().scope_id(id).sense(Sense::drag());
    if ui.ctx().is_being_dragged(id) {
        egui::DragAndDrop::set_payload(ui.ctx(), payload);
        // Desenha numa camada própria que segue o ponteiro, como o egui faz.
        let layer = egui::LayerId::new(egui::Order::Tooltip, id);
        let inner = ui.scope_builder(builder.layer_id(layer), add_contents);
        if let Some(pointer) = ui.ctx().pointer_interact_pos() {
            let delta = pointer - inner.response.rect.center();
            ui.ctx()
                .transform_layer_shapes(layer, egui::emath::TSTransform::from_translation(delta));
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        inner
    } else {
        let inner = ui.scope_builder(builder, add_contents);
        inner.response.dnd_set_drag_payload(payload);
        let response = inner.response.on_hover_cursor(egui::CursorIcon::Grab);
        egui::InnerResponse::new(inner.inner, response)
    }
}

/// Coluna central limitada pela largura do painel.
pub fn centered_column(ui: &mut Ui, max_width: f32, contents: impl FnOnce(&mut Ui)) {
    let available = ui.available_rect_before_wrap();
    let width = available.width().min(max_width);
    let mut column = available;
    column.min.x = available.center().x - width / 2.0;
    column.max.x = column.min.x + width;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(column)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.set_width(width);
            contents(ui);
        },
    );
}

/// Botão de 36 px com largura mínima opcional.
pub fn action_button(ui: &mut Ui, text: &str, primary: bool, width: f32) -> Response {
    button(ui, text, u8::from(primary), Vec2::new(width, 36.0))
}

/// Campo com a mesma margem e indicação de foco na edição de frases e backups.
pub fn text_field(ui: &mut Ui, edit: egui::TextEdit<'_>) -> Response {
    let p = window_style::current();
    let response = ui.add(
        edit.frame(
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(9, 7)),
        )
        .text_color(p.text),
    );
    if response.hovered() && !response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            8,
            Stroke::new(1.0, p.muted),
            StrokeKind::Inside,
        );
    }
    focus_ring(ui, &response, response.rect, 8.0, StrokeKind::Inside);
    response
}

/// Ficha de inserção compacta do editor de frases.
pub fn field_chip(ui: &mut Ui, text: &str) -> Response {
    let p = window_style::current();
    let font = FontId::monospace(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, p.text);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 26.0), Sense::click());
    ui.painter().rect_filled(rect, 13, p.surface_2);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 13, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, 13.0, StrokeKind::Inside);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.text);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Trilho alinhado à direita com as opções na ordem de leitura.
pub fn segmented_right<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: &[(T, &str)],
) -> Response {
    let font = font(ui);
    let width = options
        .iter()
        .map(|(_, label)| segment_width(ui, label, &font))
        .sum::<f32>()
        // Inclui o espaço depois da resposta vazia usada como base para unir as opções.
        + 2.0 * options.len() as f32
        + f32::from(TRACK_PADDING) * 2.0;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let available = ui.available_width();
        ui.allocate_ui_with_layout(
            Vec2::new(width.min(available), 36.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| segmented_in(ui, id, value, options, width > available),
        )
        .inner
    })
    .inner
}

// ------------------------------------------------------------------------------------------
// Acabamento da página Temas
// ------------------------------------------------------------------------------------------

/// Altura dos botões, abas e linhas recolhíveis.
const CONTROL: f32 = 36.0;

/// Uma linha só, cortada com reticências em `width`, centrada em `center`.
pub fn truncated_text(
    painter: &egui::Painter,
    center: egui::Pos2,
    width: f32,
    text: &str,
    size: f32,
    color: egui::Color32,
) {
    let mut font = egui::TextStyle::Body.resolve(&painter.ctx().global_style());
    font.size = size;
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = painter.layout_job(job);
    painter.galley(center - galley.size() / 2.0, galley, color);
}

/// Cartão de grupo: `surface`, borda e sombra da paleta, margem 16, na largura disponível.
pub fn card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = window_style::current();
    window_style::card_frame(&p)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add_contents(ui)
        })
        .inner
}

/// Título de um cartão, com uma ação textual à direita quando há `action`. Devolve a resposta
/// do título e se a ação foi acionada.
pub fn card_title(ui: &mut Ui, title: &str, action: Option<&str>) -> (Response, bool) {
    ui.horizontal(|ui| {
        let title = ui.label(egui::RichText::new(title).size(13.0).strong());
        let clicked = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                action.is_some_and(|action| text_action(ui, action).clicked())
            })
            .inner;
        (title, clicked)
    })
    .inner
}

/// Ação discreta em texto `muted`, sem caixa.
pub fn text_action(ui: &mut Ui, text: &str) -> Response {
    let p = window_style::current();
    let mut font = font(ui);
    font.size = 12.0;
    let galley = ui.painter().layout_no_wrap(text.into(), font, p.muted);
    let (rect, response) =
        ui.allocate_exact_size(galley.size() + Vec2::new(12.0, 6.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, p.radius, StrokeKind::Inside);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.muted);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Abas sublinhadas.
pub fn underline_tabs<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) {
    let p = window_style::current();
    ui.horizontal(|ui| {
        for (option, label) in options {
            let galley = ui
                .painter()
                .layout_no_wrap((*label).into(), font(ui), p.text);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(galley.size().x + 24.0, CONTROL), Sense::click());
            if response.clicked() {
                *value = *option;
            }
            let on = *value == *option;
            if response.hovered() {
                ui.painter()
                    .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
            }
            focus_ring(ui, &response, rect, p.radius, StrokeKind::Inside);
            ui.painter().galley_with_override_text_color(
                rect.center() - galley.size() / 2.0,
                galley,
                if on { p.text } else { p.muted },
            );
            if on {
                ui.painter().line_segment(
                    [
                        rect.left_bottom() - Vec2::new(0.0, 1.0),
                        rect.right_bottom() - Vec2::new(0.0, 1.0),
                    ],
                    Stroke::new(2.0, p.accent_ink),
                );
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, *label)
            });
            response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
    });
}

/// Linha recolhível de 36 px, com seta.
pub fn disclosure_row(ui: &mut Ui, label: &str, open: &mut bool) {
    let p = window_style::current();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), CONTROL), Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, p.radius, StrokeKind::Inside);
    ui.painter().text(
        rect.left_center() + Vec2::new(4.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        font(ui),
        p.text,
    );
    // Seta desenhada: para baixo quando aberta, para a direita quando fechada.
    let c = egui::pos2(rect.right() - 12.0, rect.center().y);
    let points = if *open {
        [(-4.0, -2.0), (0.0, 2.0), (4.0, -2.0)]
    } else {
        [(-2.0, -4.0), (2.0, 0.0), (-2.0, 4.0)]
    };
    ui.painter().add(egui::Shape::line(
        points.iter().map(|(x, y)| c + Vec2::new(*x, *y)).collect(),
        Stroke::new(1.5, p.muted),
    ));
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), *open, label)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

/// Cartão clicável de tamanho fixo; `paint` desenha o conteúdo com o `painter`. O rótulo
/// inteiro fica na dica.
pub fn tile_button(
    ui: &mut Ui,
    selected: bool,
    label: &str,
    size: Vec2,
    paint: impl FnOnce(&egui::Painter, egui::Rect),
) -> Response {
    let p = window_style::current();
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    ui.painter().rect(
        rect,
        p.radius_card,
        p.panel,
        Stroke::new(
            if selected { 2.0 } else { p.border_width },
            if selected { p.accent_ink } else { p.border },
        ),
        StrokeKind::Inside,
    );
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius_card, window_style::hover_overlay(&p));
    }
    paint(&ui.painter_at(rect), rect);
    focus_ring(ui, &response, rect, p.radius_card, StrokeKind::Inside);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
    });
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// [`segmented_wrapped`] com contorno, para o trilho aparecer sobre um cartão `surface`.
pub fn rail<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: &[(T, &str)],
) -> Response {
    let p = window_style::current();
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(p.radius)
        .show(ui, |ui| segmented_wrapped(ui, id, value, options))
        .inner
}

/// Botão secundário na largura toda, com 36 px.
pub fn wide_button(ui: &mut Ui, text: &str) -> Response {
    let p = window_style::current();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), CONTROL), Sense::click());
    ui.painter().rect(
        rect,
        p.radius,
        p.surface_2,
        Stroke::new(p.border_width, p.border),
        StrokeKind::Inside,
    );
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, p.radius, StrokeKind::Outside);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, font(ui), p.text);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Linha de formulário de 52 px; `add` desenha o controle no retângulo à direita (36 px de
/// altura, até 220 px de largura) e o rótulo fica à esquerda.
pub fn form_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = window_style::current();
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
    let width = (row.width() * 0.55).min(220.0);
    let control = egui::Rect::from_min_size(
        egui::pos2(row.right() - width, row.center().y - CONTROL / 2.0),
        Vec2::new(width, CONTROL),
    );
    let space = (row.width() - width - 12.0).max(20.0);
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font(ui), p.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(space);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(row.left(), row.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
    ui.painter().line_segment(
        [row.left_bottom(), row.right_bottom()],
        Stroke::new(1.0, p.border),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(control));
    add(&mut child)
}

/// Campo de texto de 36 px que ocupa o espaço dado, com anel de foco.
pub fn labeled_text_field(ui: &mut Ui, text: &mut String, label: &str) -> Response {
    let p = window_style::current();
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), CONTROL), Sense::hover());
    ui.painter().rect(
        rect,
        p.radius,
        p.panel,
        Stroke::new(p.border_width, p.border),
        StrokeKind::Inside,
    );
    let response = ui.put(
        rect,
        egui::TextEdit::singleline(text)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)))
            .min_size(rect.size())
            .desired_width(rect.width() - 20.0)
            .align(Align2::LEFT_CENTER)
            .text_color(p.text),
    );
    focus_ring(ui, &response, rect, p.radius, StrokeKind::Inside);
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::text_edit(ui.is_enabled(), text.as_str(), text.as_str(), "");
        info.label = Some(label.to_owned());
        info
    });
    response
}

/// Estilo de um botão de 36 px de altura.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button36Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
    DangerOutline,
}

/// Desenha uma seta simples (`v` para baixo ou `>` para a direita) sem depender da fonte.
pub fn paint_chevron(
    painter: &egui::Painter,
    center: egui::Pos2,
    down: bool,
    color: egui::Color32,
) {
    let stroke = Stroke::new(1.6, color);
    if down {
        let a = center + Vec2::new(-4.0, -2.0);
        let b = center + Vec2::new(0.0, 2.5);
        let c = center + Vec2::new(4.0, -2.0);
        painter.line_segment([a, b], stroke);
        painter.line_segment([b, c], stroke);
    } else {
        let a = center + Vec2::new(-2.0, -4.0);
        let b = center + Vec2::new(2.5, 0.0);
        let c = center + Vec2::new(-2.0, 4.0);
        painter.line_segment([a, b], stroke);
        painter.line_segment([b, c], stroke);
    }
}

/// Aba sublinhada de 36 px: texto ativo em `p.text`, inativo em `p.muted`, sublinhado de 2 px
/// em `p.accent_ink`, hover, anel de foco e cursor de mão.
pub fn underlined_tab(ui: &mut Ui, label: &str, active: bool) -> Response {
    let p = window_style::current();
    let color = if active { p.text } else { p.muted };
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(14.0), color);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 36.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, 6.0, StrokeKind::Inside);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    if active {
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 1.0,
            Stroke::new(2.0, p.accent_ink),
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Tab, ui.is_enabled(), active, label)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn button_36_inner(ui: &mut Ui, text: &str, kind: Button36Kind, full_width: bool) -> Response {
    let p = window_style::current();
    let enabled = ui.is_enabled();
    let font = font(ui);
    let text_width = ui
        .painter()
        .layout_no_wrap(text.into(), font.clone(), p.text)
        .size()
        .x;
    let width = if full_width {
        ui.available_width().max(text_width + 24.0)
    } else {
        text_width + 24.0
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let alpha = if enabled { 1.0 } else { 0.4 };
    let (fill, border, ink) = match kind {
        Button36Kind::Primary => (p.accent, p.primary_border, p.accent_text),
        Button36Kind::Secondary => (p.surface, p.border, p.text),
        Button36Kind::Ghost => (
            egui::Color32::TRANSPARENT,
            egui::Color32::TRANSPARENT,
            p.text,
        ),
        Button36Kind::Danger => (p.danger, p.danger, egui::Color32::WHITE),
        Button36Kind::DangerOutline => (
            egui::Color32::TRANSPARENT,
            p.danger.gamma_multiply(0.55),
            p.danger_text,
        ),
    };
    if matches!(kind, Button36Kind::Primary | Button36Kind::Secondary)
        && enabled
        && let Some(shadow) = p.primary_shadow
    {
        ui.painter().rect_filled(
            rect.translate(Vec2::new(shadow.offset[0] as f32, shadow.offset[1] as f32)),
            p.radius,
            shadow.color,
        );
    }
    let fill = if enabled
        && response.hovered()
        && matches!(kind, Button36Kind::Primary | Button36Kind::Danger)
    {
        hover_fill(fill, p.bg)
    } else {
        fill.gamma_multiply(alpha)
    };
    ui.painter().rect(
        rect,
        p.radius,
        fill,
        Stroke::new(p.border_width, border.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    if enabled
        && response.hovered()
        && matches!(
            kind,
            Button36Kind::Secondary | Button36Kind::Ghost | Button36Kind::DangerOutline
        )
    {
        let over = if kind == Button36Kind::DangerOutline {
            egui::Color32::from_rgba_unmultiplied(p.danger.r(), p.danger.g(), p.danger.b(), 26)
        } else {
            window_style::hover_overlay(&p)
        };
        ui.painter().rect_filled(rect, p.radius, over);
    }
    focus_ring(ui, &response, rect, p.radius, StrokeKind::Outside);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        font,
        ink.gamma_multiply(alpha),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Botão padrão de 36 px com hover, anel de foco, cursor de mão e 40% desligado.
pub fn button_36(ui: &mut Ui, text: &str, kind: Button36Kind) -> Response {
    button_36_inner(ui, text, kind, false)
}

/// Botão de 36 px em largura total.
pub fn button_36_full(ui: &mut Ui, text: &str, kind: Button36Kind) -> Response {
    button_36_inner(ui, text, kind, true)
}

/// Campo de texto de uma linha com altura fixa (36 px por padrão), fundo `p.surface`, borda
/// `p.border` e anel de foco de 2 px em `p.accent_ink`.
pub fn field_36(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    text: &mut String,
    hint: &str,
    label: &str,
    height: f32,
) -> Response {
    let p = window_style::current();
    let width = ui.available_width().max(40.0);
    let inner_h = (height - 16.0).max(16.0);
    let id = ui.make_persistent_id(id);
    let focused = ui.memory(|m| m.has_focus(id));
    let stroke = if focused {
        window_style::focus_stroke(&p)
    } else {
        Stroke::new(p.border_width, p.border)
    };
    let response = ui.add(
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(hint)
            .text_color(p.text)
            .align(egui::Align2::LEFT_CENTER)
            .desired_width((width - 20.0).max(20.0))
            .min_size(Vec2::new((width - 20.0).max(20.0), inner_h))
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(stroke)
                    .corner_radius(p.radius)
                    .inner_margin(egui::Margin::symmetric(10, 8)),
            ),
    );
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::text_edit(ui.is_enabled(), text.as_str(), text.as_str(), hint);
        info.label = Some(label.to_owned());
        info
    });
    response
}

/// Campo de texto multilinha com altura reservada (`56–64 px`), quebra dentro da largura e
/// foco de 2 px em `p.accent_ink`. Texto longo rola por dentro sem expandir o cartão.
pub fn multiline_field(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    text: &mut String,
    hint: &str,
    label: &str,
    height: f32,
    char_limit: usize,
) -> Response {
    let p = window_style::current();
    let width = ui.available_width().max(40.0);
    let inner_h = (height - 16.0).max(32.0);
    let id = ui.make_persistent_id(id);
    let focused = ui.memory(|m| m.has_focus(id));
    let stroke = if focused {
        window_style::focus_stroke(&p)
    } else {
        Stroke::new(p.border_width, p.border)
    };
    let mut response = None;
    let frame_resp = egui::Frame::new()
        .fill(p.surface)
        .stroke(stroke)
        .corner_radius(p.radius)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width((width - 20.0).max(20.0));
            ui.set_min_height(inner_h);
            ui.set_max_height(inner_h);
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .min_scrolled_height(inner_h)
                .max_height(inner_h)
                .show(ui, |ui| {
                    let edit = ui.add(
                        egui::TextEdit::multiline(text)
                            .id(id)
                            .hint_text(hint)
                            .char_limit(char_limit)
                            .text_color(p.text)
                            .frame(egui::Frame::NONE)
                            .desired_rows(2)
                            .desired_width((width - 24.0).max(20.0))
                            .min_size(Vec2::new((width - 24.0).max(20.0), inner_h)),
                    );
                    response = Some(edit);
                });
        });
    let frame_rect = frame_resp.response.rect;
    let mut response = response.unwrap_or(frame_resp.response);
    // Garante que o retângulo reportado ao AccessKit e aos chamadores respeite a caixa visível.
    response.rect = frame_rect;
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::text_edit(ui.is_enabled(), text.as_str(), text.as_str(), hint);
        info.label = Some(label.to_owned());
        info
    });
    response
}

/// Cabeçalho recolhível de 36 px com seta pintada, hover, foco de 2 px e cursor de mão.
pub fn collapsible_header_36(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    label: &str,
    open: &mut bool,
) -> Response {
    let p = window_style::current();
    let width = ui.available_width().max(60.0);
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let _ = id;
    if response.clicked() {
        *open = !*open;
        response.mark_changed();
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    focus_ring(ui, &response, rect, p.radius, StrokeKind::Inside);
    ui.painter().text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        p.text,
    );
    paint_chevron(
        ui.painter(),
        egui::pos2(rect.right() - 14.0, rect.center().y),
        *open,
        p.muted,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), *open, label)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    #[test]
    fn review_number_field_parses_comma_and_rejects_fractions_in_integers() {
        assert_eq!(super::parse_number(" 0,5 ", false), Some(0.5));
        assert_eq!(super::parse_number("12", true), Some(12.0));
        assert_eq!(super::parse_number("1,5", true), None);
        assert_eq!(super::parse_number("abc", false), None);
        assert_eq!(super::parse_number("inf", false), None);
        assert_eq!(super::format_number(0.25, false), "0,25");
    }

    #[test]
    fn review_speed_chip_uses_a_decimal_comma_and_normal_sits_on_its_value() {
        assert_eq!(super::speed_chip(0.5), "0,50×");
        assert_eq!(super::speed_chip(1.25), "1,25×");
        let normal = super::track_fraction(1.0, &(0.25..=1.5));
        assert!((normal - (1.0 - 0.25) / (1.5 - 0.25)).abs() < 1e-6);
        assert!((normal - 0.6).abs() < 1e-6);
    }

    use super::*;

    #[test]
    fn horizontal_arrows_keep_focus_with_a_neighbor() {
        let ctx = egui::Context::default();
        let mut value = 0.5;
        let mut slider_id = egui::Id::NULL;
        for frame in 0..5 {
            let input = egui::RawInput {
                events: if frame == 2 {
                    vec![egui::Event::Key {
                        key: egui::Key::ArrowRight,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Default::default(),
                    }]
                } else {
                    vec![]
                },
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate_ui(Vec2::new(220.0, 40.0), |ui| {
                        let response =
                            slider_with_chip(ui, &mut value, 0.0..=1.0, "Velocidade".into());
                        slider_id = response.id;
                        if frame == 0 {
                            response.request_focus();
                        }
                    });
                    secondary_button(ui, "Vizinho");
                });
            });
            output.textures_delta.clear();
            assert!(ctx.memory(|m| m.has_focus(slider_id)), "quadro {frame}");
        }
        assert!((value - 0.51).abs() < 0.0001);
    }

    #[test]
    fn widgets_publish_accessible_roles_values_and_selection() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut value = 0.5;
        let mut selected = 1;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            slider_with_chip(ui, &mut value, 0.0..=1.0, "Velocidade".into());
            search_field(ui, &mut "já preenchido".to_owned(), "Buscar ajuste");
            card_button(ui, true, "Pacote A", |_| {});
            theme_swatch(ui, &Theme::toolbox(), false);
            segmented(ui, "modo", &mut selected, &[(1, "Disco"), (2, "Anel")]);
        });
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        let node = |label: &str| {
            tree.nodes
                .iter()
                .map(|(_, node)| node)
                .find(|node| node.label() == Some(label))
                .unwrap()
        };
        assert_eq!(node("Buscar ajuste").role(), egui::Role::TextInput);
        assert_eq!(node("Velocidade").role(), egui::Role::Slider);
        assert_eq!(node("Velocidade").numeric_value(), Some(0.5));
        assert_eq!(node("Pacote A").role(), egui::Role::Button);
        assert_eq!(
            node("Pacote A").toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        assert_eq!(node(&Theme::toolbox().title).role(), egui::Role::Button);
        assert_eq!(node("Disco").role(), egui::Role::RadioButton);
        assert_eq!(
            node("Disco").toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        assert_eq!(
            node("Anel").toggled(),
            Some(egui::accesskit::Toggled::False)
        );
    }

    #[test]
    fn hover_preserves_opacity_and_mixes_rgb_with_background() {
        let fill = egui::Color32::from_rgba_unmultiplied(200, 150, 100, 128);
        let hovered = hover_fill(fill, egui::Color32::BLACK);
        assert_eq!(hovered.a(), fill.a());
        assert!(hovered.r() < fill.r());
        assert!(hovered.g() < fill.g());
        assert!(hovered.b() < fill.b());
    }

    #[test]
    fn switch_click_changes_value_and_response() {
        let ctx = egui::Context::default();
        let mut on = false;
        let mut rect = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            rect = switch(ui, &mut on, "Ativar", None).rect;
        });
        output.textures_delta.clear();
        let pos = rect.center();
        let input = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ],
            ..Default::default()
        };
        let mut changed = false;
        let mut output = ctx.run_ui(input, |ui| {
            changed = switch(ui, &mut on, "Ativar", None).changed();
        });
        output.textures_delta.clear();
        assert!(on);
        assert!(changed);
    }

    #[test]
    fn slider_keyboard_respects_range_and_marks_change() {
        let ctx = egui::Context::default();
        let mut value = 1.49;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.horizontal(|ui| {
                slider_with_chip(ui, &mut value, 0.25..=1.5, "1,49×".into()).request_focus();
                secondary_button(ui, "Outro");
            });
        });
        output.textures_delta.clear();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::ArrowRight,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            ..Default::default()
        };
        let mut changed = false;
        let mut output = ctx.run_ui(input, |ui| {
            ui.horizontal(|ui| {
                let response = slider_with_chip(ui, &mut value, 0.25..=1.5, "1,5×".into());
                changed = response.changed();
                assert!(response.has_focus());
                secondary_button(ui, "Outro");
            });
        });
        output.textures_delta.clear();
        assert_eq!(value, 1.5);
        assert!(changed);
    }

    /// Um quadro na paleta atual, com o instante e os eventos dados.
    fn frame(
        ctx: &egui::Context,
        time: f64,
        events: Vec<egui::Event>,
        add: impl FnMut(&mut Ui),
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, add);
        output.textures_delta.clear();
        output
    }

    fn shapes(output: &egui::FullOutput) -> Vec<egui::Shape> {
        fn flat(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(list) => list.iter().for_each(|s| flat(s, out)),
                other => out.push(other.clone()),
            }
        }
        let mut out = Vec::new();
        output.shapes.iter().for_each(|s| flat(&s.shape, &mut out));
        out
    }

    fn has_fill(output: &egui::FullOutput, color: egui::Color32) -> bool {
        shapes(output)
            .iter()
            .any(|s| matches!(s, egui::Shape::Rect(r) if r.fill == color))
    }

    fn has_focus_ring(output: &egui::FullOutput) -> bool {
        let ring = window_style::focus_stroke(&window_style::current());
        shapes(output)
            .iter()
            .any(|s| matches!(s, egui::Shape::Rect(r) if r.stroke == ring))
    }

    #[test]
    fn switch_hint_wraps_inside_width() {
        let ctx = egui::Context::default();
        let hint = "uma dica bem comprida que explica o ajuste ".repeat(5);
        let mut on = false;
        let mut rect = egui::Rect::NOTHING;
        let output = frame(&ctx, 0.0, vec![], |ui| {
            ui.allocate_ui(Vec2::new(300.0, 400.0), |ui| {
                rect = switch(ui, &mut on, "Ativar", Some(&hint)).rect;
            });
        });
        assert!(rect.height() > 48.0, "altura {}", rect.height());
        let texts: Vec<_> = shapes(&output)
            .into_iter()
            .filter_map(|s| match s {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        assert!(!texts.is_empty());
        for text in texts {
            let drawn = text.visual_bounding_rect();
            assert!(drawn.right() <= rect.right() - 60.0 + 1.0, "{drawn:?}");
            assert!(drawn.bottom() <= rect.bottom() + 1.0, "{drawn:?}");
        }
    }

    #[test]
    fn switch_has_focus_ring_and_hover() {
        let ctx = egui::Context::default();
        // O realce de passar o mouse; o trilho desligado usa `surface_2`.
        let surface_2 = window_style::hover_overlay(&window_style::current());
        let mut on = false;
        let mut rect = egui::Rect::NOTHING;
        let idle = frame(&ctx, 0.0, vec![], |ui| {
            rect = switch(ui, &mut on, "Ativar", None).rect;
        });
        assert!(!has_fill(&idle, surface_2));
        assert!(!has_focus_ring(&idle));
        let hover = frame(
            &ctx,
            0.1,
            vec![egui::Event::PointerMoved(rect.center())],
            |ui| {
                switch(ui, &mut on, "Ativar", None);
            },
        );
        assert!(has_fill(&hover, surface_2));
        assert_eq!(
            hover.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        // O foco pedido num quadro aparece pintado no seguinte.
        frame(&ctx, 0.2, vec![egui::Event::PointerGone], |ui| {
            switch(ui, &mut on, "Ativar", None).request_focus();
        });
        let focused = frame(&ctx, 0.3, vec![], |ui| {
            switch(ui, &mut on, "Ativar", None);
        });
        assert!(has_focus_ring(&focused));
    }

    #[test]
    fn switch_knob_animates_and_stops() {
        let ctx = egui::Context::default();
        let knob = |output: &egui::FullOutput| {
            shapes(output)
                .iter()
                .find_map(|s| match s {
                    egui::Shape::Circle(c) => Some(c.center.x),
                    _ => None,
                })
                .unwrap()
        };
        let run = |time: f64, mut on: bool| {
            frame(&ctx, time, vec![], |ui| {
                switch(ui, &mut on, "Ativar", None);
            })
        };
        // Os primeiros quadros do egui pedem repintura sozinhos: deixa a janela assentar.
        for step in 0..4 {
            run(f64::from(step) * 0.1, false);
        }
        let off = knob(&run(0.4, false));
        let delay = |output: &egui::FullOutput| {
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        let middle = run(1.0, true);
        assert!(delay(&middle).is_zero());
        let middle = knob(&middle);
        // 120 ms depois o botão já chegou e nada mais pede repintura.
        for step in 1..=8 {
            run(1.0 + f64::from(step) / 60.0, true);
        }
        let done = run(1.2, true);
        let end = knob(&done);
        assert!(off < middle && middle < end, "{off} {middle} {end}");
        assert_eq!(delay(&done), std::time::Duration::MAX);
    }

    #[test]
    fn segmented_hover_and_focus() {
        let ctx = egui::Context::default();
        let p = window_style::current();
        let mut value = 1;
        let mut rect = egui::Rect::NOTHING;
        let options = [(1, "Disco"), (2, "Anel")];
        let idle = frame(&ctx, 0.0, vec![], |ui| {
            rect = segmented(ui, "modo", &mut value, &options).rect;
        });
        // Trilho na superfície e opção ativa em realce neutro, sem a cor de destaque.
        assert!(has_fill(&idle, p.surface));
        assert!(has_fill(&idle, window_style::selected_overlay(&p)));
        assert!(!has_fill(&idle, p.accent));
        assert!(!has_fill(&idle, window_style::hover_overlay(&p)));
        let inactive = egui::pos2(rect.right() - 8.0, rect.center().y);
        let hover = frame(&ctx, 0.1, vec![egui::Event::PointerMoved(inactive)], |ui| {
            segmented(ui, "modo", &mut value, &options);
        });
        assert!(has_fill(&hover, window_style::hover_overlay(&p)));
        assert_eq!(
            hover.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        frame(
            &ctx,
            0.2,
            vec![egui::Event::PointerGone, key(egui::Key::Tab)],
            |ui| {
                segmented(ui, "modo", &mut value, &options);
            },
        );
        let focused = frame(&ctx, 0.3, vec![], |ui| {
            segmented(ui, "modo", &mut value, &options);
        });
        assert!(has_focus_ring(&focused));
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    #[test]
    fn buttons_have_pointing_hand_cursor() {
        for make in [primary_button, secondary_button, danger_button] {
            let ctx = egui::Context::default();
            let mut rect = egui::Rect::NOTHING;
            frame(&ctx, 0.0, vec![], |ui| rect = make(ui, "Salvar").rect);
            let hover = frame(
                &ctx,
                0.1,
                vec![egui::Event::PointerMoved(rect.center())],
                |ui| {
                    make(ui, "Salvar");
                },
            );
            assert_eq!(
                hover.platform_output.cursor_icon,
                egui::CursorIcon::PointingHand
            );
            frame(&ctx, 0.2, vec![egui::Event::PointerGone], |ui| {
                make(ui, "Salvar").request_focus();
            });
            let focused = frame(&ctx, 0.3, vec![], |ui| {
                make(ui, "Salvar");
            });
            assert!(has_focus_ring(&focused));
        }
    }

    #[test]
    fn disabled_controls_use_forty_percent_opacity() {
        let visuals = window_style::visuals(window_style::COMANDO);
        assert_eq!(visuals.disabled_alpha, 0.4);
    }
}
