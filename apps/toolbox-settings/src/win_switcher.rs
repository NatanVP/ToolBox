//! Bloco "Seletor de janelas" da página Menu (Leva 3b, Task 12 — jeito A).
//!
//! Teste manual (janela de configurações):
//! ```bash
//! cargo run -p toolbox-settings -- --config /tmp/toolbox-teste.toml
//! ```
//! Na página Menu, escolha um botão lateral → modo "Atalho" → combo `Alt+Tab` ou `Meta+Tab` →
//! selecione "Radial do ToolBox" no bloco "Seletor de janelas" → Salvar.
//!
//! Mantido num arquivo separado com prefixo `win_` para evitar conflitos com a Task 10 na
//! página Menu.

use eframe::egui::{self, FontId, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Vec2};
use toolbox_core::WindowSwitcher;

use crate::window_style;

/// Opções do seletor de janelas na ordem exibida.
pub const WIN_SWITCHER_OPTIONS: [WindowSwitcher; 2] = [WindowSwitcher::Kde, WindowSwitcher::Radial];

/// Desenha o bloco "Seletor de janelas" (Padrão do KDE | Radial do ToolBox) dentro do cartão
/// do modo Atalho quando o combo troca de janela (`Alt+Tab`, `Meta+Tab`…). Devolve a nova
/// escolha se o usuário clicou em uma opção diferente da atual.
pub fn win_switcher_block(ui: &mut egui::Ui, current: WindowSwitcher) -> Option<WindowSwitcher> {
    let p = window_style::current();
    ui.add_space(14.0);
    ui.label(
        egui::RichText::new("Seletor de janelas")
            .size(13.0)
            .variation("wght", 600.0)
            .color(p.text),
    );
    ui.add_space(6.0);

    let main = usize::from(current.is_radial());
    let switched = win_switcher_rail(
        ui,
        "win-switcher",
        WIN_SWITCHER_OPTIONS.map(WindowSwitcher::label),
        main,
    );
    let mut picked = match switched {
        Some(0) => WindowSwitcher::Kde,
        Some(1) if !current.is_radial() => WindowSwitcher::Radial,
        _ => current,
    };
    if picked.is_radial() {
        ui.add_space(6.0);
        let styles = [WindowSwitcher::Radial, WindowSwitcher::RadialThumbnails];
        let style = usize::from(picked == WindowSwitcher::RadialThumbnails);
        if let Some(i) = win_switcher_rail(
            ui,
            "win-switcher-style",
            ["Apps e janelas", "Miniaturas"],
            style,
        ) {
            picked = styles[i];
        }
    }

    ui.add_space(6.0);
    let hint = match picked {
        WindowSwitcher::Kde => {
            "Usa o seletor do próprio KDE; girar a roda do mouse percorre as janelas."
        }
        WindowSwitcher::Radial => {
            "Abre uma roda com os apps no cursor; empurre para fora para escolher a janela. \
             Soltar no centro cancela."
        }
        WindowSwitcher::RadialThumbnails => {
            "Aponte para uma miniatura e solte para focar. Gire a roda para mudar de página."
        }
    };
    ui.label(egui::RichText::new(hint).size(12.0).color(p.muted));

    (picked != current).then_some(picked)
}

/// Trilho de duas opções no estilo do trilho de modos da página Menu.
fn win_switcher_rail(
    ui: &mut egui::Ui,
    id: &str,
    options: [&str; 2],
    current: usize,
) -> Option<usize> {
    let p = window_style::current();
    let total_w = ui.available_width().clamp(200.0, 400.0);
    let height = 36.0;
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
    let seg_w = inner.width() / options.len() as f32;
    let radius = (p.radius - 2.0).max(2.0);
    let mut picked = None;

    for (index, option) in options.into_iter().enumerate() {
        let seg = Rect::from_min_size(
            Pos2::new(inner.left() + index as f32 * seg_w, inner.top()),
            Vec2::new(seg_w, inner.height()),
        );
        let active = current == index;
        let resp = ui.interact(seg, ui.make_persistent_id((id, index)), Sense::click());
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
        let mut job = egui::text::LayoutJob::single_section(option.to_owned(), fmt);
        job.wrap = egui::text::TextWrapping::truncate_at_width((seg.width() - 8.0).max(20.0));
        let galley = painter.layout_job(job);
        painter.galley(seg.center() - galley.size() / 2.0, galley, color);

        resp.widget_info(|| egui::WidgetInfo::selected(Role::RadioButton, true, active, option));
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            picked = Some(index);
        }
    }

    picked
}
