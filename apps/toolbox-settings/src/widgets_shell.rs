//! Moldura da janela no visual Adesivo: ícone e abas do topo, cabeçalho e coluna de página,
//! título de seção e linhas de configuração. Tudo sai da paleta da janela.

use eframe::egui::{
    self, Color32, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::window_style;

/// Altura de uma aba do topo.
pub const TAB_HEIGHT: f32 = 36.0;
/// Lado do ícone à esquerda das abas.
pub const ICON: f32 = 36.0;
/// Altura do rodapé de salvar.
pub const FOOTER: f32 = 64.0;
/// Largura máxima da coluna de conteúdo.
const COLUMN: f32 = 860.0;
/// Margem lateral do conteúdo; encolhe em janelas estreitas.
const SIDE: f32 = 64.0;
const ROW_HEIGHT: f32 = 56.0;
const ROW_PAD: f32 = 12.0;

/// Texto numa fonte do tamanho `size` e peso `weight` (só as fontes variáveis o seguem).
pub fn weighted(text: &str, size: f32, weight: f32, color: egui::Color32) -> egui::text::LayoutJob {
    let family = egui::FontFamily::Name(window_style::current().font_body.into());
    let format = egui::TextFormat {
        font_id: egui::FontId::new(size, family),
        color,
        coords: egui::epaint::text::VariationCoords::new([("wght", weight)]),
        ..Default::default()
    };
    egui::text::LayoutJob::single_section(text.to_owned(), format)
}

/// Aba do topo. A ativa é um adesivo âmbar com borda e sombra dura; as outras, só texto,
/// com realce sob o ponteiro. `pending` acrescenta o aviso de alterações não salvas
/// depois do rótulo.
pub fn tab_item(ui: &mut Ui, label: &str, active: bool, pending: bool) -> Response {
    let p = window_style::current();
    let wght = if active { 600.0 } else { 500.0 };
    let ink = if active { p.accent_text } else { p.text };
    let galley = ui.painter().layout_job(weighted(label, 14.0, wght, ink));
    let dot = if pending { 14.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + 28.0 + dot, TAB_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    let radius = p.radius;
    if active {
        if let Some(shadow) = p.primary_shadow {
            let offset = Vec2::new(shadow.offset[0] as f32, shadow.offset[1] as f32);
            ui.painter()
                .rect_filled(rect.translate(offset), radius, shadow.color);
        }
        ui.painter().rect(
            rect,
            radius,
            p.accent,
            Stroke::new(p.border_width, p.border),
            StrokeKind::Inside,
        );
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius, window_style::hover_overlay(&p));
    }
    let at = egui::pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, ink);
    if pending {
        ui.painter().circle_filled(
            egui::pos2(rect.right() - 14.0, rect.center().y),
            3.5,
            if active { p.accent_text } else { p.accent_2 },
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(3.0),
            radius + 3.0,
            window_style::focus_stroke(&p),
            StrokeKind::Inside,
        );
    }
    let name = if pending {
        format!("{label}, alterações não salvas")
    } else {
        label.to_owned()
    };
    response.widget_info(|| egui::WidgetInfo::selected(Role::Tab, true, active, &name));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Pontos de um caminho em `viewBox 0 0 100 100`, levados para `rect`. `inner` aplica antes a
/// escala de 96% em volta do centro que o SVG do ícone usa na carta, no J e na seta.
fn icon_point(rect: Rect, inner: bool, x: f32, y: f32) -> Pos2 {
    let (x, y) = if inner {
        (50.0 + (x - 50.0) * 0.96, 50.0 + (y - 50.0) * 0.96)
    } else {
        (x, y)
    };
    rect.min + Vec2::new(x, y) * (rect.width() / 100.0)
}

/// Pontos de uma curva quadrática de `a` a `b` com controle `c`, sem o primeiro.
fn quad(a: [f32; 2], c: [f32; 2], b: [f32; 2], steps: usize) -> Vec<[f32; 2]> {
    (1..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            [
                u * u * a[0] + 2.0 * u * t * c[0] + t * t * b[0],
                u * u * a[1] + 2.0 * u * t * c[1] + t * t * b[1],
            ]
        })
        .collect()
}

/// Triângulos preenchidos de uma só cor: o J e a seta não são convexos, e o caminho do egui
/// só preenche polígonos convexos.
fn fill_triangles(ui: &Ui, points: &[Pos2], triangles: &[[usize; 3]], color: Color32) {
    let mut mesh = egui::Mesh::default();
    for &point in points {
        mesh.colored_vertex(point, color);
    }
    for &[a, b, c] in triangles {
        mesh.add_triangle(a as u32, b as u32, c as u32);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// O ícone Valete cursor (`docs/research/icone/valete-cursor-tile.svg`): ladrilho verde-água,
/// carta creme, J azul-noite e seta âmbar.
pub fn app_icon(ui: &mut Ui, side: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let k = side / 100.0;
    let night = Color32::from_rgb(0x17, 0x1b, 0x2e);
    let painter = ui.painter();
    painter.rect_filled(rect, 22.0 * k, Color32::from_rgb(0x2b, 0xb3, 0xa3));
    let card = Rect::from_min_max(
        icon_point(rect, true, 18.0, 10.0),
        icon_point(rect, true, 75.0, 88.0),
    );
    painter.rect(
        card,
        9.0 * 0.96 * k,
        Color32::from_rgb(0xf6, 0xf1, 0xe7),
        Stroke::new(3.0 * 0.96 * k, night),
        StrokeKind::Middle,
    );
    // O J: barra de cima, haste e o gancho entre a curva de fora e a de dentro, nas
    // coordenadas do caminho antes de `translate(28 26) scale(0.36 0.44)`.
    let j = |[x, y]: [f32; 2]| icon_point(rect, true, 28.0 + x * 0.36, 26.0 + y * 0.44);
    let mut outer = vec![[100.0, 61.0]];
    outer.extend(quad([100.0, 61.0], [100.0, 100.0], [56.0, 100.0], 8));
    outer.extend(quad([56.0, 100.0], [13.0, 100.0], [0.0, 69.0], 8));
    let mut inner = vec![[70.0, 59.0]];
    inner.extend(quad([70.0, 59.0], [70.0, 73.0], [53.0, 73.0], 8));
    inner.extend(quad([53.0, 73.0], [33.0, 73.0], [25.0, 54.0], 8));
    let mut points: Vec<Pos2> = [
        [20.0, 0.0],
        [100.0, 0.0],
        [100.0, 26.0],
        [20.0, 26.0],
        [70.0, 26.0],
        [100.0, 61.0],
        [70.0, 61.0],
    ]
    .into_iter()
    .map(j)
    .collect();
    let mut triangles = vec![[0, 1, 2], [0, 2, 3], [4, 2, 5], [4, 5, 6]];
    let base = points.len();
    for (o, i) in outer.iter().zip(&inner) {
        points.push(j(*o));
        points.push(j(*i));
    }
    for step in 0..outer.len() - 1 {
        let (o0, i0) = (base + 2 * step, base + 2 * step + 1);
        let (o1, i1) = (o0 + 2, i0 + 2);
        triangles.push([o0, o1, i1]);
        triangles.push([o0, i1, i0]);
    }
    fill_triangles(ui, &points, &triangles, night);
    // A seta, em leque a partir da ponta, e o contorno por cima.
    let arrow: Vec<Pos2> = [
        [53.0, 47.0],
        [90.0, 68.0],
        [74.0, 73.0],
        [83.0, 86.0],
        [73.0, 92.0],
        [64.0, 79.0],
        [54.0, 88.0],
    ]
    .into_iter()
    .map(|[x, y]| icon_point(rect, true, x, y))
    .collect();
    fill_triangles(
        ui,
        &arrow,
        &[[0, 1, 2], [0, 2, 5], [0, 5, 6], [2, 3, 4], [2, 4, 5]],
        Color32::from_rgb(0xf2, 0xa9, 0x3b),
    );
    ui.painter().add(egui::Shape::closed_line(
        arrow,
        Stroke::new(3.5 * 0.96 * k, night),
    ));
    response
}

/// Coluna central de até 860 px, com 64 px de margem lateral quando há espaço.
pub fn page_column(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let available = ui.available_width();
    let side = ((available - 640.0) / 2.0).clamp(24.0, SIDE);
    crate::widgets::centered_column(ui, (available - 2.0 * side).min(COLUMN), contents);
}

/// Cabeçalho: título, a frase que diz para que serve a página e uma divisória.
pub fn page_header(ui: &mut Ui, title: &str, sentence: &str) {
    let p = window_style::current();
    // Os visuais com fonte de título própria (Arcade) a mantêm aqui.
    let mut job = weighted(title, 26.0, 600.0, p.text);
    job.sections[0].format.font_id.family = egui::FontFamily::Name(p.font_title.into());
    ui.add(egui::Label::new(job).wrap());
    ui.add(egui::Label::new(egui::RichText::new(sentence).size(13.0).color(p.muted)).wrap());
    ui.add_space(8.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, p.border));
    ui.add_space(12.0);
}

/// Título de seção, sem caixa em volta.
pub fn section_title(ui: &mut Ui, title: &str) -> Response {
    let p = window_style::current();
    ui.add_space(8.0);
    ui.label(weighted(title, 15.0, 600.0, p.text))
}

/// Grupo de ajustes como no protótipo: o título fora e as linhas dentro de um cartão branco
/// com borda e sombra dura. Devolve a resposta do grupo inteiro (título e cartão).
pub fn group<R>(
    ui: &mut Ui,
    title: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.scope(|ui| {
        section_title(ui, title);
        ui.add_space(4.0);
        card_group(ui, add)
    })
}

/// Só o cartão de um grupo, sem título; deixa à direita e embaixo o espaço da sombra.
pub fn card_group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = window_style::current();
    let shadow = p
        .shadow
        .map_or(0.0, |s| f32::from(s.offset[0].max(s.offset[1])));
    let width = ui.available_width() - shadow;
    let inner = ui
        .allocate_ui(Vec2::new(width, 0.0), |ui| {
            window_style::card_frame(&p)
                .inner_margin(egui::Margin::symmetric(6, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(ui)
                })
                .inner
        })
        .inner;
    ui.add_space(shadow + 8.0);
    inner
}

/// Título de seção, com uma nota curta à direita.
pub fn section_heading(ui: &mut Ui, title: &str, note: Option<&str>) -> Response {
    ui.horizontal(|ui| {
        let p = window_style::current();
        let title = ui.label(weighted(title, 15.0, 600.0, p.text));
        if let Some(note) = note {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(weighted(note, 12.0, 400.0, p.muted));
            });
        }
        title
    })
    .inner
}

/// Título e ajuda de uma linha, já com a quebra em `width`.
fn row_text(
    ui: &Ui,
    title: &str,
    help: Option<&str>,
    width: f32,
) -> (
    std::sync::Arc<egui::Galley>,
    Option<std::sync::Arc<egui::Galley>>,
) {
    let p = window_style::current();
    let galley = |text: &str, size: f32, color| {
        let mut job = weighted(text, size, 400.0, color);
        job.wrap.max_width = width.max(60.0);
        ui.painter().layout_job(job)
    };
    (
        galley(title, 14.0, p.text),
        help.map(|help| galley(help, 12.0, p.muted)),
    )
}

/// Reserva a linha (mínimo 56 px), pinta o realce e o texto à esquerda.
fn row_frame(
    ui: &mut Ui,
    title: &str,
    help: Option<&str>,
    control: f32,
    sense: Sense,
) -> (Rect, Response) {
    row_frame_with(ui, title, help, control, sense, false)
}

/// Como [`row_frame`]; com `chip`, o título vai num chip verde-água (nome de botão).
fn row_frame_with(
    ui: &mut Ui,
    title: &str,
    help: Option<&str>,
    control: f32,
    sense: Sense,
    chip: bool,
) -> (Rect, Response) {
    let p = window_style::current();
    let width = ui.available_width();
    let (title, help) = row_text(ui, title, help, width - control - 3.0 * ROW_PAD);
    let chip_pad = if chip {
        Vec2::new(8.0, 3.0)
    } else {
        Vec2::ZERO
    };
    let text = title.size().y
        + 2.0 * chip_pad.y
        + help.as_ref().map_or(0.0, |h| h.size().y + 2.0 + chip_pad.y);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, (text + 20.0).max(ROW_HEIGHT)), sense);
    if ui.rect_contains_pointer(rect) {
        ui.painter()
            .rect_filled(rect, 10, window_style::row_overlay(&p));
    }
    let mut at = egui::pos2(rect.left() + ROW_PAD, rect.center().y - text / 2.0);
    let height = title.size().y + 2.0 * chip_pad.y;
    if chip {
        let chip_rect = Rect::from_min_size(at, title.size() + 2.0 * chip_pad);
        ui.painter().rect(
            chip_rect,
            8.0,
            p.accent_2,
            Stroke::new(p.border_width.min(2.0), p.border),
            StrokeKind::Inside,
        );
        ui.painter().galley(at + chip_pad, title, p.accent_text);
    } else {
        ui.painter().galley(at, title, p.text);
    }
    if let Some(help) = help {
        at.y += height + 2.0 + chip_pad.y;
        ui.painter().galley(at, help, p.muted);
    }
    (rect, response)
}

/// Linha de configuração: texto à esquerda e `add` desenhando o controle à direita, numa
/// faixa de `control` px (no máximo 60% da linha).
pub fn setting_row<R>(
    ui: &mut Ui,
    title: &str,
    help: Option<&str>,
    control: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> (Response, R) {
    let control = control.min(ui.available_width() * 0.6);
    let (rect, response) = row_frame(ui, title, help, control, Sense::hover());
    let area = Rect::from_min_max(
        egui::pos2(rect.right() - ROW_PAD - control, rect.top()),
        egui::pos2(rect.right() - ROW_PAD, rect.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let inner = add(&mut child);
    (response, inner)
}

/// Como [`setting_row`], com o título num chip verde-água: o nome de um botão do controle.
pub fn chip_row<R>(
    ui: &mut Ui,
    chip: &str,
    help: Option<&str>,
    control: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> (Response, R) {
    let control = control.min(ui.available_width() * 0.6);
    let (rect, response) = row_frame_with(ui, chip, help, control, Sense::hover(), true);
    let area = Rect::from_min_max(
        egui::pos2(rect.right() - ROW_PAD - control, rect.top()),
        egui::pos2(rect.right() - ROW_PAD, rect.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let inner = add(&mut child);
    (response, inner)
}

/// Linha com interruptor: a linha inteira liga e desliga.
pub fn switch_row(ui: &mut Ui, on: &mut bool, title: &str, help: Option<&str>) -> Response {
    let p = window_style::current();
    let (rect, mut response) = row_frame(ui, title, help, 38.0, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let track = Rect::from_center_size(
        egui::pos2(rect.right() - ROW_PAD - 19.0, rect.center().y),
        Vec2::new(38.0, 22.0),
    );
    // Só pede repintura enquanto o botão desliza.
    let t = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    paint_switch(ui, track, t);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, 10, window_style::focus_stroke(&p), StrokeKind::Inside);
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, title));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Trilho e botão de um interruptor em `track`; `t` vai de desligado (0) a ligado (1).
/// Ligado é verde-água; o trilho e o botão têm sempre a linha de controle
/// ([`window_style::control_line`]): azul-noite na clara.
pub fn paint_switch(ui: &Ui, track: Rect, t: f32) {
    let p = window_style::current();
    let edge = Stroke::new(p.border_width.min(2.0), window_style::control_line(&p));
    let radius = track.height() / 2.0;
    ui.painter().rect(
        track,
        radius,
        p.surface_2.lerp_to_gamma(p.accent_2, t),
        edge,
        StrokeKind::Inside,
    );
    let knob = egui::pos2(
        egui::lerp((track.left() + radius)..=(track.right() - radius), t),
        track.center().y,
    );
    ui.painter().circle(knob, radius - 5.0, p.surface, edge);
}

/// Linha de ajuste com controle largo: o nome numa coluna à esquerda e o controle no resto.
pub fn field_line(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) -> Response {
    let p = window_style::current();
    ui.horizontal_top(|ui| {
        ui.set_min_height(ROW_HEIGHT);
        let column = (ui.available_width() * 0.25).clamp(110.0, 180.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(column, ROW_HEIGHT), Sense::hover());
        let (galley, _) = row_text(ui, title, None, column - ROW_PAD);
        ui.painter().galley(
            egui::pos2(
                rect.left() + ROW_PAD,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            p.text,
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_space(10.0);
            add(ui);
        });
        response
    })
    .inner
}

/// Tema na grade da página Temas: linha de 52 px com a amostra redonda e o nome. `thumb`
/// é a miniatura do menu naquele tema.
pub fn theme_row(
    ui: &mut Ui,
    theme: &toolbox_core::Theme,
    thumb: Option<egui::TextureId>,
    selected: bool,
    width: f32,
    note: Option<&str>,
) -> Response {
    let p = window_style::current();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 52.0), Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    if selected {
        ui.painter()
            .rect_filled(rect, 10, window_style::selected_overlay(&p));
        ui.painter()
            .rect_stroke(rect, 10, Stroke::new(1.0, p.accent_ink), StrokeKind::Inside);
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 10, window_style::row_overlay(&p));
    }
    let center = egui::pos2(rect.left() + 28.0, rect.center().y);
    let [r, g, b] = theme.palette.background.rgb();
    ui.painter()
        .circle_filled(center, 20.0, egui::Color32::from_rgb(r, g, b));
    ui.painter()
        .circle_stroke(center, 20.0, Stroke::new(1.0, p.border));
    if let Some(thumb) = thumb {
        ui.painter().image(
            thumb,
            Rect::from_center_size(center, Vec2::splat(36.0)),
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
    let mut job = weighted(&theme.title, 13.0, 400.0, p.text);
    // Sobra o canto direito para a lixeira dos temas do usuário.
    job.wrap = egui::text::TextWrapping::truncate_at_width((width - 92.0).max(20.0));
    let galley = ui.painter().layout_job(job);
    // Com etiqueta, o título sobe para ela caber embaixo.
    let lift = if note.is_some() { 8.0 } else { 0.0 };
    ui.painter().galley(
        egui::pos2(
            rect.left() + 58.0,
            rect.center().y - galley.size().y / 2.0 - lift,
        ),
        galley,
        p.text,
    );
    if let Some(note) = note {
        ui.painter().text(
            egui::pos2(rect.left() + 58.0, rect.center().y + 10.0),
            egui::Align2::LEFT_CENTER,
            note,
            egui::FontId::proportional(11.0),
            p.muted,
        );
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, 10, window_style::focus_stroke(&p), StrokeKind::Inside);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, &theme.title)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_row_paints_the_button_name_on_accent_2() {
        let ctx = egui::Context::default();
        window_style::set_current(&ctx, window_style::ADESIVO);
        let p = window_style::current();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            chip_row(ui, "LB", Some("Aperta esta tecla."), 200.0, |_| ());
        });
        output.textures_delta.clear();
        let chip = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == p.accent_2 => Some(r.clone()),
                _ => None,
            })
            .expect("sem o chip");
        assert_eq!(chip.stroke.color, p.border);
        let name = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "LB" => Some(t.clone()),
                _ => None,
            })
            .expect("sem o nome");
        assert!(chip.rect.contains_rect(name.visual_bounding_rect()));
        assert_eq!(name.fallback_color, p.accent_text);
    }

    #[test]
    fn dark_switch_and_speed_track_use_the_control_line() {
        // Na Adesivo escura, a borda do interruptor desligado e o trilho ainda não percorrido
        // da velocidade usam a linha de controle (≥ 3:1 sobre o painel), não a borda quase
        // preta.
        let ctx = egui::Context::default();
        let p = window_style::ADESIVO_ESCURO;
        window_style::set_current(&ctx, p);
        let line = window_style::control_line(&p);
        let mut speed = 0.25;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), Sense::hover());
            paint_switch(ui, rect, 0.0);
            crate::widgets::slider_with_chip(ui, &mut speed, 0.25..=1.5, "0,25×".into());
        });
        output.textures_delta.clear();
        let mut shapes = Vec::new();
        fn flat(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|s| flat(s, out)),
                other => out.push(other.clone()),
            }
        }
        output
            .shapes
            .iter()
            .for_each(|c| flat(&c.shape, &mut shapes));
        let track = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Rect(r) if r.rect.size() == Vec2::new(38.0, 22.0) => Some(r.clone()),
                _ => None,
            })
            .expect("sem o trilho do interruptor");
        assert_eq!(track.stroke.color, line);
        assert!(shapes.iter().any(
            |s| matches!(s, egui::Shape::Circle(c) if c.radius < 10.0 && c.stroke.color == line)
        ));
        assert!(
            shapes
                .iter()
                .any(|s| matches!(s, egui::Shape::LineSegment { stroke, .. }
                if stroke.width == 4.0 && stroke.color == line)),
            "trilho da velocidade"
        );
    }

    #[test]
    fn app_icon_fills_its_square() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app_icon(ui, ICON);
        });
        output.textures_delta.clear();
        // Ladrilho, carta, J (malha) e seta (malha e contorno), tudo dentro do quadrado.
        let tile = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) => Some(r.rect),
                _ => None,
            })
            .unwrap();
        assert_eq!(tile.size(), Vec2::splat(ICON));
        let meshes = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Mesh(m) => Some(m.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(meshes.len(), 2);
        for mesh in meshes {
            assert!(mesh.vertices.iter().all(|v| tile.contains(v.pos)));
        }
    }
}
