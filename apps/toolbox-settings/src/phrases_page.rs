//! Página "Frases": lista à esquerda; à direita, o editor com as fichas de campo e a prévia.
//!
//! Os dados são os `[[snippets]]` do rascunho do `config.toml`; salvar e desfazer ficam na
//! barra comum da janela.

use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{self, Role, Sense, Vec2};
use toolbox_core::snippets::{
    self, Expansion, MAX_SNIPPETS, NAME_MAX, Snippet, SnippetCtx, TEXT_MAX_BYTES,
};

use crate::studio_page::{
    CardIcon, collection_icon_button, list_panel, list_row_frame, menu_action, move_buttons,
};
use crate::{widgets, widgets_shell, window_style};

/// Ficha, o que ela insere, o trecho que fica selecionado (início e fim, em caracteres) e a
/// dica.
const CHIPS: [(&str, &str, (usize, usize), &str); 5] = [
    (
        "{data}",
        "{data}",
        (6, 6),
        "A data de hoje, como 07/12/2026.",
    ),
    ("{hora}", "{hora}", (6, 6), "A hora de agora, como 14:05."),
    (
        "{clipboard}",
        "{clipboard}",
        (11, 11),
        "O que você copiou por último.",
    ),
    (
        "{seleção}",
        "{seleção}",
        (9, 9),
        "O texto selecionado na hora de colar a frase.",
    ),
    (
        "{perguntar:…}",
        "{perguntar:rótulo}",
        (11, 17),
        "Pergunta antes de colar. O rótulo é o nome da pergunta.",
    ),
];

#[derive(Default)]
pub struct PhrasesPage {
    selected: usize,
    /// Frase à espera da confirmação para apagar.
    confirm: Option<usize>,
    /// A lista mudou de lugar: o cursor e o desfazer do editor eram de outra frase.
    reset_editor: bool,
}

/// O que a lista ou o menu ⋯ pediram, aplicado depois do desenho.
enum Edit {
    Create,
    Duplicate,
    Delete,
    Move(usize, usize),
}

impl PhrasesPage {
    /// Abre a página já na frase `name`, se ela existir.
    pub fn select_named(&mut self, snippets: &[Snippet], name: Option<&str>) {
        self.selected = name
            .and_then(|name| snippets.iter().position(|s| s.name == name))
            .unwrap_or(0);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, snippets: &mut Vec<Snippet>) {
        let p = window_style::current();
        self.selected = self.selected.min(snippets.len().saturating_sub(1));
        widgets_shell::page_header(
            ui,
            "Frases",
            "Textos prontos para colar pelo item \"Frases\" do menu.",
        );
        if let Some(error) = snippets::validate(snippets).first() {
            ui.colored_label(p.danger_text, error);
        }
        let mut edit = None;
        if snippets.is_empty() {
            empty(ui, &mut edit);
        } else {
            egui::Panel::left("phrases-list")
                .default_size(260.0)
                .resizable(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin {
                    right: 8,
                    ..egui::Margin::ZERO
                }))
                .show(ui, |ui| self.list(ui, snippets, &mut edit));
            egui::CentralPanel::default()
                .frame(egui::Frame::new().inner_margin(egui::Margin {
                    left: 16,
                    ..egui::Margin::ZERO
                }))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("phrases-editor-scroll")
                        .show(ui, |ui| {
                            self.editor(ui, &mut snippets[self.selected], &mut edit)
                        });
                });
        }
        if let Some(edit) = edit {
            self.apply(snippets, edit);
        }
        self.confirm_dialog(ui.ctx(), snippets);
    }

    fn list(&mut self, ui: &mut egui::Ui, snippets: &[Snippet], edit: &mut Option<Edit>) {
        let p = window_style::current();
        ui.set_min_size(ui.available_size());
        ui.add_enabled_ui(snippets.len() < MAX_SNIPPETS, |ui| {
            if widgets::action_button(ui, "+ Nova frase", false, ui.available_width()).clicked() {
                *edit = Some(Edit::Create);
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("phrases-list-scroll")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (index, snippet) in snippets.iter().enumerate() {
                    ui.push_id(index, |ui| {
                        let on = index == self.selected;
                        let (rect, hovered) = list_row_frame(ui, 56.0);
                        let row = ui
                            .interact(rect, ui.scope_id().with("row"), Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if row.clicked() {
                            row.request_focus();
                        }
                        if on {
                            ui.painter().rect_filled(
                                rect,
                                10.0,
                                window_style::selected_overlay(&p),
                            );
                        }
                        if row.has_focus() {
                            ui.painter().rect_stroke(
                                rect,
                                10,
                                window_style::focus_stroke(&p),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let arrows = egui::Rect::from_min_size(
                            egui::pos2(rect.right() - 36.0, rect.center().y - 12.0),
                            Vec2::new(32.0, 24.0),
                        );
                        if let Some((from, to)) = move_buttons(
                            ui,
                            arrows,
                            (index, snippets.len()),
                            &snippet.name,
                            hovered || row.has_focus(),
                        ) {
                            *edit = Some(Edit::Move(from, to));
                        } else if row.clicked() {
                            self.selected = index;
                        }
                        let text = egui::Rect::from_min_max(
                            rect.left_top() + Vec2::new(10.0, 4.0),
                            egui::pos2(arrows.left() - 6.0, rect.bottom() - 4.0),
                        );
                        let (top, bottom) = text.split_top_bottom_at_fraction(0.5);
                        bold_line(ui, top, &snippet.name);
                        first_line(ui, bottom, snippet.text.lines().next().unwrap_or_default());
                        let label = format!("Frase {}", snippet.name);
                        row.widget_info(|| {
                            egui::WidgetInfo::selected(Role::Button, true, on, &label)
                        });
                    });
                }
            });
    }

    fn editor(&mut self, ui: &mut egui::Ui, snippet: &mut Snippet, edit: &mut Option<Edit>) {
        let p = window_style::current();
        let caption = ui.colored_label(p.muted, "Nome");
        ui.horizontal(|ui| {
            widgets::text_field(
                ui,
                egui::TextEdit::singleline(&mut snippet.name)
                    .char_limit(NAME_MAX / 2)
                    .align(egui::Align2::LEFT_CENTER)
                    .min_size(Vec2::new(0.0, 36.0))
                    .desired_width(
                        (ui.available_width() - 36.0 - ui.spacing().item_spacing.x).max(0.0),
                    ),
            )
            .labelled_by(caption.id);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
            let more = collection_icon_button(
                ui,
                rect,
                "phrase-more",
                &format!("Mais ações para {}", snippet.name),
                CardIcon::More,
                true,
            );
            egui::Popup::menu(&more)
                .frame(list_panel().inner_margin(4))
                .show(|ui| {
                    ui.set_min_width(124.0);
                    if menu_action(ui, "Duplicar", p.text) {
                        *edit = Some(Edit::Duplicate);
                    }
                    if menu_action(ui, "Apagar", p.danger_text) {
                        *edit = Some(Edit::Delete);
                    }
                });
        });
        ui.add_space(8.0);
        let id = editor_id(self.selected);
        if std::mem::take(&mut self.reset_editor) {
            TextEditState::default().store(ui.ctx(), id);
        }
        let caption = ui.colored_label(p.muted, "Texto");
        widgets::text_field(
            ui,
            egui::TextEdit::multiline(&mut snippet.text)
                .id(id)
                .code_editor()
                .desired_rows(8)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(caption.id);
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(p.muted, "Inserir:");
            for (chip, field, select, hint) in CHIPS {
                if widgets::field_chip(ui, chip).on_hover_text(hint).clicked() {
                    insert(ui.ctx(), id, &mut snippet.text, field, select);
                }
            }
        });
        ui.add_space(12.0);
        widgets_shell::section_title(ui, "Vai colar assim");
        ui.scope(|ui| {
            if snippet.text.is_empty() {
                ui.colored_label(p.muted, "A prévia aparece aqui");
                return;
            }
            let unix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let offset = toolbox_linux::localtime::utc_offset(unix);
            ui.label(preview(&snippet.text, unix, offset));
        });
        ui.colored_label(
            p.muted,
            "Na prévia, o copiado, a seleção e as respostas são exemplos.",
        );
    }

    fn apply(&mut self, snippets: &mut Vec<Snippet>, edit: Edit) {
        match edit {
            Edit::Create if snippets.len() < MAX_SNIPPETS => {
                add_snippet(snippets);
                self.selected = snippets.len() - 1;
            }
            Edit::Duplicate if snippets.len() < MAX_SNIPPETS => {
                let Some(mut copy) = snippets.get(self.selected).cloned() else {
                    return;
                };
                copy.name = copy_name(snippets, &copy.name);
                self.selected += 1;
                snippets.insert(self.selected, copy);
            }
            Edit::Delete => {
                self.confirm = Some(self.selected);
                return;
            }
            Edit::Move(from, to) if from < snippets.len() && to < snippets.len() => {
                snippets.swap(from, to);
                if self.selected == from {
                    self.selected = to;
                } else if self.selected == to {
                    self.selected = from;
                }
            }
            Edit::Create | Edit::Duplicate | Edit::Move(..) => return,
        }
        self.reset_editor = true;
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context, snippets: &mut Vec<Snippet>) {
        let Some(index) = self.confirm else {
            return;
        };
        let Some(name) = snippets.get(index).map(|s| s.name.clone()) else {
            self.confirm = None;
            return;
        };
        match crate::confirm(
            ctx,
            "phrase-delete",
            "Apagar a frase?",
            &format!("\"{name}\" sai da lista quando você salvar."),
            "Apagar",
        ) {
            Some(true) => {
                snippets.remove(index);
                self.confirm = None;
                self.selected = index.min(snippets.len().saturating_sub(1));
                self.reset_editor = true;
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }
}

fn editor_id(index: usize) -> egui::Id {
    egui::Id::unique(("phrase-text", index))
}

/// Troca a seleção do editor (ou o fim do texto, se ele nunca teve cursor) por `field`,
/// devolve o foco e deixa `select` marcado.
fn insert(
    ctx: &egui::Context,
    id: egui::Id,
    text: &mut String,
    field: &str,
    select: (usize, usize),
) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let len = text.chars().count();
    let (start, end) = state.cursor.char_range().map_or((len, len), |range| {
        let [a, b] = range.sorted_cursors();
        (usize::from(a.index).min(len), usize::from(b.index).min(len))
    });
    let byte = |at: usize| text.char_indices().nth(at).map_or(text.len(), |(i, _)| i);
    let range = byte(start)..byte(end);
    if text.len() - range.len() + field.len() > TEXT_MAX_BYTES {
        return;
    }
    text.replace_range(range, field);
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(start + select.0),
        CCursor::new(start + select.1),
    )));
    state.store(ctx, id);
    ctx.memory_mut(|memory| memory.request_focus(id));
}

fn empty(ui: &mut egui::Ui, edit: &mut Option<Edit>) {
    let p = window_style::current();
    ui.with_layout(
        egui::Layout::top_down(egui::Align::Center).with_main_align(egui::Align::Center),
        |ui| {
            list_panel()
                .inner_margin(24)
                .corner_radius(12)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.heading("Crie sua primeira frase");
                        ui.colored_label(
                            p.muted,
                            egui::RichText::new(
                                "Uma assinatura, um endereço, uma resposta pronta…",
                            )
                            .size(12.0),
                        );
                        ui.add_space(8.0);
                        if widgets::action_button(ui, "Criar frase", true, 0.0).clicked() {
                            *edit = Some(Edit::Create);
                        }
                    });
                });
        },
    );
}

fn bold_line(ui: &egui::Ui, rect: egui::Rect, text: &str) {
    let format = egui::TextFormat {
        font_id: egui::FontId::proportional(13.0),
        color: window_style::current().text,
        coords: egui::epaint::text::VariationCoords::new([("wght", 700.0)]),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
        galley,
        window_style::current().text,
    );
}

fn first_line(ui: &egui::Ui, rect: egui::Rect, text: &str) {
    let muted = window_style::current().muted;
    // Só o que pode caber na linha: o texto pode ter 64 KiB.
    let head: String = text.chars().take(80).collect();
    let mut job =
        egui::text::LayoutJob::simple_singleline(head, egui::FontId::monospace(11.0), muted);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
        galley,
        muted,
    );
}

/// Frase nova, com um nome que ainda não existe.
fn add_snippet(snippets: &mut Vec<Snippet>) {
    let mut n = snippets.len() + 1;
    while snippets.iter().any(|s| s.name == format!("Frase {n}")) {
        n += 1;
    }
    snippets.push(Snippet {
        name: format!("Frase {n}"),
        text: String::new(),
    });
}

/// "nome (cópia)", "nome (cópia 2)"…, sempre dentro de [`NAME_MAX`].
fn copy_name(snippets: &[Snippet], name: &str) -> String {
    // Sobra para " (cópia 200)".
    let mut end = name.len().min(NAME_MAX - 16);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let base = &name[..end];
    let mut candidate = format!("{base} (cópia)");
    let mut n = 2;
    while snippets.iter().any(|s| s.name == candidate) {
        candidate = format!("{base} (cópia {n})");
        n += 1;
    }
    candidate
}

/// A frase expandida pelo núcleo com dados de exemplo; `{perguntar:x}` vira `[x]`.
fn preview(text: &str, unix: i64, utc_offset: i32) -> String {
    let ctx = SnippetCtx {
        unix,
        utc_offset,
        clipboard: Some("texto copiado".into()),
        selection: Some("texto selecionado".into()),
        answers: snippets::ask_labels(text)
            .iter()
            .map(|label| format!("[{label}]"))
            .collect(),
    };
    match snippets::expand(text, &ctx) {
        Expansion::Ready(out) => out,
        // Há uma resposta por rótulo: o núcleo não tem o que perguntar.
        Expansion::NeedsInput(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Section, Settings};
    use std::path::PathBuf;

    const SOURCE: &str = "# meu config\n[[snippets]]\n# a saudação\nname = \"Oi\"\ntext = \"ab\"\n\n\
                          [[snippets]]\n# o fecho\nname = \"Tchau\"\ntext = \"até\" # fim\n";

    struct Window {
        ctx: egui::Context,
        app: Settings,
        dir: PathBuf,
        width: f32,
    }

    impl Drop for Window {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Window {
        fn open(name: &str, source: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("toolbox-phrases-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            std::fs::write(&path, source).unwrap();
            let mut app = crate::test_settings(path).unwrap();
            app.section = Section::Phrases;
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::window_fonts());
            ctx.enable_accesskit();
            let mut window = Self {
                ctx,
                app,
                dir,
                width: 1366.0,
            };
            window.frame(vec![]);
            window.frame(vec![]);
            window
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    // Alta o bastante para o botão do inspetor do Menu não ficar abaixo da
                    // rolagem, já descontada a linha de abas do topo.
                    egui::vec2(self.width, 960.0),
                )),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let mut output = self.ctx.run_ui(raw, |ui| {
                eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest());
            });
            output.textures_delta.clear();
            output
        }

        fn find(&mut self, matches: impl Fn(&egui::accesskit::Node) -> bool) -> Option<egui::Pos2> {
            let output = self.frame(vec![]);
            output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .filter(|(_, node)| matches(node))
                .find_map(|(_, node)| node.bounds())
                .map(|b| egui::pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0))
        }

        fn has(&mut self, label: &str) -> bool {
            self.find(|n| n.label() == Some(label)).is_some()
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
            self.frame(vec![]);
        }

        fn click(&mut self, label: &str) {
            let pos = self
                .find(|n| n.label() == Some(label))
                .unwrap_or_else(|| panic!("Controle ausente: {label}"));
            self.click_at(pos);
        }

        fn click_editor(&mut self) {
            let pos = self
                .find(|n| n.role() == egui::accesskit::Role::MultilineTextInput)
                .expect("área de texto");
            self.click_at(pos);
        }

        fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
        }

        fn painted(&mut self) -> Vec<String> {
            self.frame(vec![])
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        }

        fn names(&self) -> Vec<&str> {
            self.app
                .config
                .snippets
                .iter()
                .map(|s| s.name.as_str())
                .collect()
        }
    }

    #[test]
    fn phrases_chips_and_single_empty_state() {
        use crate::ui_test;
        for width in [900.0, 1366.0] {
            let mut w = Window::open(&format!("empty-{width}"), "snippets = []\n");
            w.width = width;
            w.frame(vec![]);
            let out = w.frame(vec![]);
            assert!(ui_test::node(&out, "+ Nova frase").is_none());
            let create = ui_test::bounds(&out, "Criar frase");
            // Sem barra lateral: o botão fica no meio da janela.
            assert!((create.center().x - width / 2.0).abs() < 16.0);
            w.click("Criar frase");
            let out = w.frame(vec![]);
            let chip = ui_test::bounds(&out, "{clipboard}");
            assert_eq!(chip.height(), 26.0);
            assert!(chip.right() < width);
            let text = ui_test::texts(&out)
                .find(|t| t.galley.text() == "{clipboard}")
                .unwrap();
            assert_eq!(
                text.galley.job.sections[0].format.font_id,
                egui::FontId::monospace(12.0)
            );
            assert!(ui_test::node(&out, "A prévia aparece aqui").is_some());
            let create = ui_test::bounds(&out, "+ Nova frase");
            assert_eq!(create.height(), 36.0);
            assert!(create.width() > 220.0);
            w.click("{clipboard}");
            assert_eq!(w.app.config.snippets[0].text, "{clipboard}");
            assert!(w.painted().iter().any(|text| text == "texto copiado"));
        }
    }

    #[test]
    fn phrases_page_lists_and_creates() {
        let mut w = Window::open("list", SOURCE);
        assert!(w.has("Frase Oi") && w.has("Frase Tchau"));
        w.click("+ Nova frase");
        assert_eq!(w.names(), ["Oi", "Tchau", "Frase 3"]);
        assert!(w.has("Frase Frase 3"));
        assert!(w.app.section_pending(Section::Phrases));
        assert!(!w.app.section_pending(Section::General));
        let mut empty = Window::open("empty", "snippets = []\n");
        assert!(
            empty
                .painted()
                .iter()
                .any(|t| t == "Crie sua primeira frase")
        );
        empty.click("Criar frase");
        assert_eq!(empty.names(), ["Frase 1"]);
    }

    #[test]
    fn new_snippets_get_unique_names() {
        let mut w = Window::open("unique", "snippets = []\n");
        w.click("Criar frase");
        for _ in 0..2 {
            w.click("+ Nova frase");
        }
        w.app.config.snippets.remove(1);
        w.click("+ Nova frase");
        assert!(toolbox_core::snippets::validate(&w.app.config.snippets).is_empty());
    }

    #[test]
    fn chip_inserts_field_at_cursor() {
        let mut w = Window::open("chip", SOURCE);
        w.click_editor();
        w.key(egui::Key::Home, egui::Modifiers::NONE);
        w.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
        w.click("{data}");
        assert_eq!(w.app.config.snippets[0].text, "a{data}b");
        // O foco volta ao texto, logo depois do campo.
        w.frame(vec![egui::Event::Text("!".into())]);
        assert_eq!(w.app.config.snippets[0].text, "a{data}!b");
        // Em "perguntar", o rótulo já vem selecionado para ser trocado.
        w.click("{perguntar:…}");
        w.frame(vec![egui::Event::Text("nome".into())]);
        assert_eq!(w.app.config.snippets[0].text, "a{data}!{perguntar:nome}b");
        for chip in ["{hora}", "{clipboard}", "{seleção}"] {
            assert!(w.has(chip), "{chip}");
        }
    }

    #[test]
    fn live_preview_expands_fields() {
        assert_eq!(
            preview(
                "{data} {hora} {clipboard} {seleção} {perguntar:nome}",
                1_796_652_309,
                0
            ),
            "07/12/2026 14:05 texto copiado texto selecionado [nome]"
        );
        let mut w = Window::open("preview", SOURCE);
        w.click_editor();
        w.key(egui::Key::A, egui::Modifiers::COMMAND);
        w.frame(vec![egui::Event::Text("Oi {perguntar:nome}!".into())]);
        let painted = w.painted();
        assert!(painted.iter().any(|t| t == "Oi [nome]!"), "{painted:?}");
    }

    #[test]
    fn duplicate_keeps_the_whole_name_within_the_limit() {
        let name = "Assinatura completa do trabalho";
        assert_eq!(copy_name(&[], name), format!("{name} (cópia)"));
        let long = copy_name(&[], &"é".repeat(NAME_MAX / 2));
        assert!(
            long.len() <= NAME_MAX && long.ends_with("é (cópia)"),
            "{long}"
        );
    }

    #[test]
    fn delete_from_menu_asks_and_removes() {
        let mut w = Window::open("delete", SOURCE);
        w.click("Mais ações para Oi");
        w.click("Duplicar");
        assert_eq!(w.names(), ["Oi", "Oi (cópia)", "Tchau"]);
        w.click("Mais ações para Oi (cópia)");
        w.click("Apagar");
        assert_eq!(w.names().len(), 3, "apagar precisa perguntar antes");
        assert!(w.painted().iter().any(|t| t == "Apagar a frase?"));
        w.click("Apagar");
        assert_eq!(w.names(), ["Oi", "Tchau"]);
    }

    #[test]
    fn phrases_section_removed_from_general() {
        let mut w = Window::open("general", SOURCE);
        w.app.section = Section::General;
        let painted = w.painted();
        assert!(!painted.iter().any(|t| t == "FRASES"), "{painted:?}");
        assert!(!w.has("Nova frase"));
        let found = crate::search("frases");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, Section::Phrases);
    }

    #[test]
    fn menu_inspector_has_edit_phrases_button() {
        let source = format!(
            "{SOURCE}\n[[menu.items]]\nlabel = \"Frases\"\naction = {{ type = \"snippets\" }}\n\
             [[menu.items]]\nlabel = \"Fecho\"\naction = {{ type = \"snippet\", name = \"Tchau\" }}\n\
             [[menu.items]]\nlabel = \"Tela\"\naction = {{ type = \"screenshot\", region = true }}\n"
        );
        let mut w = Window::open("inspector", &source);
        for (item, selected) in [(0, 0), (1, 1)] {
            w.app.section = Section::Menu;
            w.app.menu_page.select_for_tests(item);
            // A página recém-aberta assenta os painéis no primeiro quadro.
            w.frame(vec![]);
            w.click("Editar frases…");
            assert_eq!(w.app.section, Section::Phrases);
            assert_eq!(w.app.phrases_page.selected, selected);
        }
        w.app.section = Section::Menu;
        w.app.menu_page.select_for_tests(2);
        assert!(!w.has("Editar frases…"));
    }

    #[test]
    fn save_keeps_config_comments() {
        let mut w = Window::open("save", SOURCE);
        // Descer a primeira frase: o ▼ aparece com o ponteiro na linha.
        let row = w.find(|n| n.label() == Some("Frase Oi")).expect("linha");
        w.frame(vec![egui::Event::PointerMoved(row)]);
        w.click("Descer");
        assert_eq!(w.names(), ["Tchau", "Oi"]);
        w.click("+ Nova frase");
        w.app.save_all();
        assert_eq!(w.app.pending_count(), 0, "{}", w.app.status);
        let text = std::fs::read_to_string(w.dir.join("config.toml")).unwrap();
        for comment in ["# meu config", "# a saudação", "# o fecho", "# fim"] {
            assert!(text.contains(comment), "{comment}: {text}");
        }
        let saved = toolbox_core::Config::from_toml_str(&text).unwrap();
        let names: Vec<_> = saved.snippets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Tchau", "Oi", "Frase 3"], "{text}");
    }
}
