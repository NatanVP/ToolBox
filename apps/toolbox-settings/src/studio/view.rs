//! Partes desenhadas do Estúdio: painel de opções, vistas (relatório, diferença, tabela,
//! árvore), diferença por palavras do "Ver diferenças" e os números da barra de baixo.

use eframe::egui::{self, Color32, RichText, Stroke, text::LayoutJob};
use toolbox_core::studio::{
    DiffKind, DiffLine, InfoRow, OptionKind, OptionValue, OptionValues, Table, ToolSpec, TreeNode,
};
pub use toolbox_core::word_diff::{Piece, word_diff};

use crate::widgets;
use crate::window_style::{self, WindowPalette};

/// Desenha os controles das opções; `true` se algum valor mudou.
pub fn options(ui: &mut egui::Ui, spec: &ToolSpec, values: &mut OptionValues) -> bool {
    let mut changed = false;
    let mut group: Option<&str> = None;
    for (i, option) in spec.options.iter().enumerate() {
        if option.group != group {
            group = option.group;
            if let Some(title) = group {
                ui.add_space(6.0);
                window_style::caption(ui, title);
            }
        }
        let key = option.key.to_owned();
        match option.kind {
            OptionKind::Toggle { default } => {
                let mut on = match values.get(&key) {
                    Some(OptionValue::Bool(b)) => *b,
                    _ => default,
                };
                if widgets::switch(ui, &mut on, option.label, None).changed() {
                    values.insert(key, OptionValue::Bool(on));
                    changed = true;
                }
            }
            OptionKind::Choice { choices, .. } => {
                window_style::caption(ui, option.label);
                let mut current: &'static str = choices
                    .iter()
                    .map(|(id, _)| *id)
                    .find(|id| *id == spec.text(values, option.key))
                    .unwrap_or_else(|| choices.first().map_or("", |c| c.0));
                let before = current;
                let opts: Vec<(&'static str, &str)> =
                    choices.iter().map(|(id, label)| (*id, *label)).collect();
                widgets::segmented_wrapped(ui, ("studio-opt", spec.id, i), &mut current, &opts);
                if current != before {
                    values.insert(key, OptionValue::Text(current.to_owned()));
                    changed = true;
                }
            }
            OptionKind::Text {
                placeholder,
                multiline,
                max_chars,
                ..
            } => {
                window_style::caption(ui, option.label);
                let mut text = spec.text(values, option.key).to_owned();
                let p = window_style::current();
                let response = egui::Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(p.border_width, p.border))
                    .corner_radius(p.radius)
                    .inner_margin(6)
                    .show(ui, |ui| {
                        let edit = if multiline {
                            egui::TextEdit::multiline(&mut text).desired_rows(3)
                        } else {
                            egui::TextEdit::singleline(&mut text)
                        };
                        ui.add(
                            edit.hint_text(placeholder)
                                .char_limit(max_chars.unwrap_or(usize::MAX))
                                .frame(egui::Frame::NONE)
                                .desired_width(ui.available_width()),
                        )
                    })
                    .inner;
                if response.changed() {
                    values.insert(key, OptionValue::Text(text));
                    changed = true;
                }
            }
            OptionKind::Number { min, max, .. } => {
                window_style::caption(ui, option.label);
                let mut n = spec.number(values, option.key) as f64;
                if widgets::number_field(ui, ("studio-num", spec.id, i), &mut n, true) {
                    let v = (n.round() as i64).clamp(min, max.max(min));
                    values.insert(key, OptionValue::Number(v));
                    changed = true;
                }
            }
        }
    }
    if spec.options.is_empty() {
        ui.colored_label(window_style::current().muted, "Sem opções.");
    }
    changed
}

/// O relatório de uma ferramenta (Contar, Validar, Estatística, JWT…).
pub fn info(ui: &mut egui::Ui, rows: &[InfoRow]) {
    let p = window_style::current();
    egui::Grid::new("studio-info")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .striped(false)
        .show(ui, |ui| {
            for row in rows {
                ui.colored_label(p.muted, &row.label);
                ui.add(egui::Label::new(RichText::new(&row.value).color(p.text)).wrap());
                ui.end_row();
            }
        });
}

/// Linhas de diferença (Comparar textos, Comparar JSON).
pub fn diff_lines(ui: &mut egui::Ui, lines: &[DiffLine]) {
    let p = window_style::current();
    for line in lines {
        let (mark, color) = match line.kind {
            DiffKind::Same => ("  ", p.muted),
            DiffKind::Added => ("+ ", added(p)),
            DiffKind::Removed => ("− ", removed(p)),
        };
        ui.label(
            RichText::new(format!("{mark}{}", line.text))
                .monospace()
                .color(color),
        );
    }
}

fn added(p: WindowPalette) -> Color32 {
    if p.dark {
        Color32::from_rgb(74, 222, 128)
    } else {
        Color32::from_rgb(0x1a, 0x7f, 0x37)
    }
}

fn removed(p: WindowPalette) -> Color32 {
    if p.dark {
        Color32::from_rgb(240, 86, 92)
    } else {
        p.danger_text
    }
}

/// A tabela do CSV, com cabeçalho fixo e rolagem nos dois sentidos.
pub fn table(ui: &mut egui::Ui, t: &Table) {
    let p = window_style::current();
    egui::ScrollArea::both()
        .id_salt("studio-table")
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Grid::new("studio-table-grid")
                .striped(true)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    for h in &t.headers {
                        ui.label(RichText::new(h).strong().color(p.text));
                    }
                    ui.end_row();
                    // Uma tabela enorme só desenha as primeiras 2000 linhas; o texto continua
                    // inteiro no Resultado.
                    for row in t.rows.iter().take(2000) {
                        for cell in row {
                            ui.label(RichText::new(cell).color(p.text));
                        }
                        ui.end_row();
                    }
                });
            if t.rows.len() > 2000 {
                ui.colored_label(
                    p.muted,
                    format!("Mostrando 2000 de {} linhas.", t.rows.len()),
                );
            }
        });
}

/// A árvore do JSON: objetos e listas abrem e fecham; abre até o 2º nível.
pub fn tree(ui: &mut egui::Ui, node: &TreeNode) {
    egui::ScrollArea::both()
        .id_salt("studio-tree")
        .auto_shrink(false)
        .show(ui, |ui| tree_node(ui, node, 0, "$"));
}

fn tree_node(ui: &mut egui::Ui, node: &TreeNode, depth: usize, path: &str) {
    let p = window_style::current();
    if node.children.is_empty() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&node.key).color(p.text));
            ui.label(RichText::new(&node.preview).monospace().color(p.accent_ink));
            ui.colored_label(p.muted, node.kind);
        });
        return;
    }
    egui::CollapsingHeader::new(
        RichText::new(format!("{}  {}", node.key, node.preview)).color(p.text),
    )
    .id_salt(("studio-tree", path.to_owned()))
    .default_open(depth < 2)
    .show(ui, |ui| {
        for (i, child) in node.children.iter().enumerate().take(5000) {
            tree_node(ui, child, depth + 1, &format!("{path}/{i}"));
        }
    });
}

/// Quantidade de trechos contíguos alterados (inserções ou remoções).
pub fn diff_count(pieces: &[Piece]) -> usize {
    let changed = |piece: &Piece| matches!(piece, Piece::Added(_) | Piece::Removed(_));
    pieces
        .chunk_by(|a, b| changed(a) == changed(b))
        .filter(|group| group.first().is_some_and(changed))
        .count()
}

/// Cada sequência contígua de inserções e remoções conta como um trecho.
pub fn diff_summary(pieces: &[Piece]) -> String {
    match diff_count(pieces) {
        0 => "Nenhuma diferença.".into(),
        1 => "1 trecho mudou".into(),
        count => format!("{count} trechos mudaram"),
    }
}

/// O "Ver diferenças" pintado: removido riscado em vermelho, inserido com fundo verde.
pub fn diff_job(pieces: &[Piece], p: WindowPalette) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = egui::FontId::monospace(14.0);
    // Cores da prancha: removido rgba(240,86,92,0.25) e adicionado rgba(74,222,128,0.22).
    let added_bg = Color32::from_rgba_unmultiplied(74, 222, 128, 56);
    let removed_bg = Color32::from_rgba_unmultiplied(240, 86, 92, 64);
    for piece in pieces {
        let mut format = egui::TextFormat {
            font_id: font.clone(),
            color: p.text,
            ..Default::default()
        };
        let text = match piece {
            Piece::Same(t) => t,
            Piece::Added(t) => {
                format.background = added_bg;
                t
            }
            Piece::Removed(t) => {
                format.color = removed(p);
                format.background = removed_bg;
                format.strikethrough = Stroke::new(1.0, removed(p));
                t
            }
        };
        job.append(text, 0.0, format);
    }
    job
}

/// `12 → 8 linhas · 340 → 290 caracteres`.
#[cfg(test)]
pub fn status(original: &str, result: &str) -> String {
    let lines = |s: &str| if s.is_empty() { 0 } else { s.lines().count() };
    let chars = |s: &str| s.chars().count();
    format!(
        "{} → {} linhas · {} → {} caracteres",
        lines(original),
        lines(result),
        chars(original),
        chars(result)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_diff_marks_changes_and_rebuilds_both_sides() {
        let pieces = word_diff("o gato preto", "o gato branco");
        let new: String = pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Same(t) | Piece::Added(t) => Some(t.as_str()),
                Piece::Removed(_) => None,
            })
            .collect();
        let old: String = pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Same(t) | Piece::Removed(t) => Some(t.as_str()),
                Piece::Added(_) => None,
            })
            .collect();
        assert_eq!(new, "o gato branco");
        assert_eq!(old, "o gato preto");
        assert!(pieces.contains(&Piece::Added("branco".into())));
        assert!(pieces.contains(&Piece::Removed("preto".into())));
    }

    #[test]
    fn diff_highlights_changed_word_inside_long_line() {
        let before = "A versão preliminar já inclui todos os detalhes do relatório para revisão.";
        let after = "A versão final já inclui todos os detalhes do relatório para revisão.";
        let palette = window_style::current();
        let job = diff_job(&word_diff(before, after), palette);
        let sections: Vec<_> = job
            .sections
            .iter()
            .map(|section| {
                let range = section.byte_range.start.0..section.byte_range.end.0;
                (&job.text[range], &section.format)
            })
            .collect();

        assert_eq!(
            sections.iter().map(|(text, _)| *text).collect::<Vec<_>>(),
            [
                "A versão ",
                "preliminar",
                "final",
                " já inclui todos os detalhes do relatório para revisão.",
            ]
        );
        let removed = sections[1].1;
        let added = sections[2].1;
        assert!(removed.strikethrough.width > 0.0);
        assert!(removed.background.r() > removed.background.g());
        assert!((1..255).contains(&removed.background.a()));
        assert_eq!(added.strikethrough, Stroke::NONE);
        assert!(added.background.g() > added.background.r());
        assert!((1..255).contains(&added.background.a()));
        for (_, unchanged) in [sections[0], sections[3]] {
            assert_eq!(unchanged.color, palette.text);
            assert_eq!(unchanged.background, Color32::TRANSPARENT);
            assert_eq!(unchanged.strikethrough, Stroke::NONE);
        }
    }

    #[test]
    fn status_counts_lines_and_chars() {
        assert_eq!(
            status("Maçã\nbanana\n", "MAÇÃ"),
            "2 → 1 linhas · 12 → 4 caracteres"
        );
        assert_eq!(status("", ""), "0 → 0 linhas · 0 → 0 caracteres");
    }
}
