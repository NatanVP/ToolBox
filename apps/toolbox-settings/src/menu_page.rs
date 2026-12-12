//! Página "Menu" das configurações no estilo D1 · O mouse anotado: mouse desenhado à esquerda
//! com os dois botões laterais clicáveis e o trilho de modos (Menu radial | Uma ação | Atalho),
//! anel radial / cartão de ação / editor de atalho no centro, e inspetor + lista de ações à
//! direita. Toda decisão fica em [`crate::menu_model`]; widgets próprios ficam em
//! [`widgets_menu`].

#[path = "widgets_menu.rs"]
pub(crate) mod widgets_menu;

use crate::shortcut_record;

use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Vec2,
};
use toolbox_core::config::ButtonRole;
use toolbox_core::menu::{DESCRIPTION_MAX_CHARS, MAX_ITEMS_PER_LEVEL, default_description};
use toolbox_core::snippets::Snippet;
use toolbox_core::studio::{Category as StudioCategory, StudioConfig, StudioOpen};
use toolbox_core::{Config, DictationMode, Menu, MenuItem, Rgba, SideButton, ThemeCatalog};

use crate::apps_list::{self, AppEntry, AppsSection};
use crate::icon_cache::{IconCache, IconSource};
use crate::menu_model::{
    self, ButtonMode, CatalogEntry, Category, Device, EntryKind, HIGHLIGHTS, MenuModel, OpenKind,
    Removal, StudioPill, is_drawer,
};
use crate::studio_page::{CardIcon, collection_icon_button, menu_action, move_buttons};
use crate::widgets::{self, Button36Kind};
use crate::window_style::{self, WindowPalette};

/// Cores da janela: a paleta única de `settings.window_theme` ([`crate::window_style`]).
fn pal() -> WindowPalette {
    window_style::current()
}

/// Raio e proporções base do radial (escala com o espaço disponível).
const RADIAL_SIDE: f32 = 470.0;
const RING_RADIUS: f32 = 176.0;
const SLOT_SIZE: Vec2 = Vec2::new(104.0, 88.0);
const HUB_RADIUS: f32 = 60.0;
/// Espaço reservado por fora do anel para os selos (dos lados e em cima/embaixo).
const BADGE_ROOM: Vec2 = Vec2::new(44.0, 32.0);

/// Largura útil abaixo da qual as três colunas empilham em uma só (cobre janelas de 900 px).
const NARROW_WIDTH: f32 = 920.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Radial,
    List,
}

/// Atalhos gravados lembrados em fichas; o mais antigo sai.
const MAX_RECORDED_SHORTCUTS: usize = 12;

/// Quem recebe a próxima tecla apertada na janela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recording {
    Shortcut(SideButton),
    Item(menu_model::ItemId),
}

/// Estado da gravação do botão do controle de um item, compartilhado com a thread que espera.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PadRecording {
    Idle,
    Waiting(menu_model::ItemId),
    Got(menu_model::ItemId, u16),
    Failed(String),
}

/// Estado da gravação do botão do item, global na janela: o inspetor e as fichas do desenho do
/// controle começam a mesma gravação.
fn item_pad_state(ctx: &egui::Context) -> Arc<Mutex<PadRecording>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with(
            egui::Id::unique("toolbox-item-pad-button-recording"),
            || Arc::new(Mutex::new(PadRecording::Idle)),
        )
        .clone()
    })
}

/// Tema oferecido no seletor ancorado, com a paleta radial para a miniatura.
struct ThemeChoice {
    name: String,
    title: String,
    accent: Color32,
    background: Color32,
    surface: Color32,
}

pub struct MenuPage {
    model: MenuModel,
    entries: Vec<CatalogEntry>,
    view: View,
    category: Option<Category>,
    query: String,
    icon_query: String,
    picker_open: bool,
    focus_icon_search: bool,
    focus_catalog_search: bool,
    button: SideButton,
    /// Mantém a aba "Uma ação" visível ao escolher uma ação de teclas no catálogo (ex.: Copiar).
    mode_override: Option<(SideButton, ButtonMode)>,
    snippets: Vec<Snippet>,
    themes: Vec<ThemeChoice>,
    notice: String,
    notice_is_error: bool,
    icons: IconCache,
    pub(crate) apps: AppsSection,
    /// Busca da "Ferramenta inicial" da pílula do Estúdio.
    studio_tool_query: String,
    /// Pedido de abrir a página Frases, lido pela janela.
    edit_phrases: Option<Option<String>>,
    /// Vaga em arraste no radial para trocar de posição.
    radial_drag: Option<usize>,
    /// Dá foco inicial a "Cancelar" quando o diálogo de remoção abre.
    confirm_was_open: bool,
    long_press: widgets_menu::LongPressControl,
    /// `[settings] shortcuts`: atalhos gravados, em edição e os salvos.
    shortcuts: Vec<String>,
    saved_shortcuts: Vec<String>,
    recording: Option<Recording>,
    recorder: shortcut_record::Recorder,
    record_hint: bool,
    /// Aba da página: Mouse (os botões laterais) ou Controle (o menu principal pelo controle).
    device: Device,
    /// Botão do controle em foco no desenho (ponteiro numa linha, numa ficha ou no botão).
    pad_focus: Option<u16>,
}

impl MenuPage {
    pub fn new(menu: Menu, ai_dictation: DictationMode, show_descriptions: bool) -> Self {
        Self {
            model: MenuModel::new(menu, show_descriptions),
            entries: menu_model::catalog(ai_dictation),
            view: View::Radial,
            category: None,
            query: String::new(),
            icon_query: String::new(),
            edit_phrases: None,
            picker_open: false,
            focus_icon_search: false,
            focus_catalog_search: false,
            button: SideButton::Back,
            mode_override: None,
            snippets: Vec::new(),
            themes: Vec::new(),
            notice: String::new(),
            notice_is_error: false,
            icons: IconCache::new(),
            apps: Default::default(),
            studio_tool_query: String::new(),
            radial_drag: None,
            confirm_was_open: false,
            long_press: Default::default(),
            shortcuts: Vec::new(),
            saved_shortcuts: Vec::new(),
            recording: None,
            recorder: Default::default(),
            record_hint: false,
            device: Device::Mouse,
            pad_focus: None,
        }
    }

    /// Aba aberta (Mouse ou Controle).
    #[cfg(test)]
    pub fn device(&self) -> Device {
        self.device
    }

    /// Troca de aba. O controle abre sempre o menu principal (`[menu]`): a aba Controle o
    /// edita; a aba Mouse volta ao menu do botão escolhido.
    pub fn show_device(&mut self, device: Device) {
        if self.device == device {
            return;
        }
        self.device = device;
        self.picker_open = false;
        self.radial_drag = None;
        self.cancel_recording();
        match device {
            Device::Pad => self.model.show_main_menu(),
            Device::Mouse => {
                if self.active_mode() == ButtonMode::RadialMenu {
                    self.model.sync_active_menu_for(self.button);
                }
            }
        }
    }

    /// Modo exibido para o botão ativo no trilho e no painel central.
    fn active_mode(&self) -> ButtonMode {
        if self.device == Device::Pad {
            return ButtonMode::RadialMenu;
        }
        if let Some((btn, mode)) = self.mode_override
            && btn == self.button
        {
            return mode;
        }
        menu_model::button_mode(self.model.button_role(self.button)).unwrap_or(ButtonMode::Action)
    }

    fn select_button(&mut self, button: SideButton) {
        self.button = button;
        self.mode_override = None;
        self.picker_open = false;
        self.model.sync_active_menu_for(button);
    }

    fn switch_mode(&mut self, mode: ButtonMode) {
        self.mode_override = Some((self.button, mode));
        self.picker_open = false;
        self.model.set_button_mode(self.button, mode);
    }

    pub fn menu(&self) -> &Menu {
        self.model.menu()
    }

    pub fn menus(&self) -> &std::collections::BTreeMap<String, Menu> {
        self.model.menus()
    }

    /// Opção "Mostrar descrições" como está no editor (salva junto do menu).
    pub fn show_descriptions(&self) -> bool {
        self.model.show_descriptions()
    }

    /// Sincroniza a opção compartilhada com a página geral sem perder o menu em edição.
    pub fn set_show_descriptions(&mut self, on: bool) {
        self.model.sync_show_descriptions(on);
    }

    pub fn pending_draft_count(&self) -> usize {
        self.model.pending_draft_count()
    }

    pub fn has_pending(&self) -> bool {
        self.model.changes() > 0
            || self.model.has_drafts()
            || self.shortcuts != self.saved_shortcuts
    }

    fn start_recording(&mut self, target: Recording) {
        self.recording = Some(target);
        self.recorder = Default::default();
        self.record_hint = false;
    }

    /// O botão que abre o menu pelo controle: não pode ser gravado como atalho de item.
    pub fn set_pad_trigger(&mut self, code: u16) {
        self.model.pad_trigger = code;
    }

    /// O botão liga/desliga do modo mouse: também não pode ser atalho de item.
    pub fn set_pad_toggle(&mut self, code: Option<u16>) {
        self.model.set_pad_toggle(code);
    }

    /// O botão do Alt+Tab do controle: também não pode ser atalho de item.
    pub fn set_pad_switcher(&mut self, code: Option<u16>) {
        self.model.pad_switcher = code;
    }

    pub fn cancel_recording(&mut self) {
        self.recording = None;
    }

    /// Enquanto grava, as teclas da janela são só da gravação: a janela chama isto antes de
    /// desenhar qualquer coisa que tenha atalho próprio (Ctrl+S, Ctrl+K).
    pub fn capture_keys(&mut self, ctx: &egui::Context) {
        let Some(target) = self.recording else {
            return;
        };
        // Trocar de botão, de modo ou de item abandona a gravação.
        let (still_there, kind) = match target {
            Recording::Shortcut(button) => (
                button == self.button && self.active_mode() == ButtonMode::Keys,
                shortcut_record::Kind::Combo,
            ),
            Recording::Item(id) => (
                self.active_mode() == ButtonMode::RadialMenu
                    && self.model.selected().and_then(|i| self.model.id_of(i)) == Some(id),
                shortcut_record::Kind::ItemKey,
            ),
        };
        if !still_there {
            self.recording = None;
            return;
        }
        match self.recorder.capture(ctx, kind) {
            None => return,
            Some(shortcut_record::Capture::Refused) => self.record_hint = true,
            Some(shortcut_record::Capture::Cancel) => self.recording = None,
            Some(shortcut_record::Capture::Done(text)) => {
                self.recording = None;
                match target {
                    Recording::Shortcut(button) => {
                        self.model.set_button_combo(button, &text);
                        self.model.end_typing();
                        self.remember_shortcut(text);
                    }
                    Recording::Item(_) => {
                        if let Some(index) = self.model.selected() {
                            self.model.set_key(index, Some(text));
                            self.model.end_typing();
                        }
                    }
                }
            }
        }
        ctx.request_repaint();
    }

    fn remember_shortcut(&mut self, combo: String) {
        let known = menu_model::KEY_PRESETS
            .iter()
            .copied()
            .chain(self.shortcuts.iter().map(String::as_str))
            .any(|other| other.eq_ignore_ascii_case(&combo));
        if !known {
            self.shortcuts.push(combo);
            if self.shortcuts.len() > MAX_RECORDED_SHORTCUTS {
                self.shortcuts.remove(0);
            }
        }
    }

    /// A barra comum também precisa respeitar rascunhos inválidos do inspetor.
    pub fn save_problem(&self) -> Option<String> {
        self.model.problems().into_iter().next()
    }

    /// Preferências de tema, papéis dos botões e menus extras compartilham o histórico de
    /// desfazer do menu. Também carrega as frases atuais para o cartão do inspetor.
    pub fn load_theme_preferences(&mut self, config: &toolbox_core::Config) {
        self.model.load_config_extras(config);
        self.shortcuts = config.settings.shortcuts.clone();
        self.saved_shortcuts = self.shortcuts.clone();
        self.recording = None;
        self.snippets = config.snippets.clone();
        self.mode_override = None;
        if self.device == Device::Pad {
            self.model.show_main_menu();
        } else {
            self.model.sync_active_menu_for(self.button);
        }
    }

    pub fn apply_theme_preferences(&self, config: &mut toolbox_core::Config) {
        self.model.apply_config_extras(config);
        config.settings.shortcuts = self.shortcuts.clone();
    }

    /// Remove referências a um tema apagado do rascunho e da linha de base dos menus.
    pub fn forget_theme(&mut self, name: &str) {
        self.model.forget_theme(name);
    }

    /// Depois de gravar com sucesso: o menu salvo vira a referência das mudanças, sem perder
    /// a gaveta aberta nem a seleção.
    pub fn mark_saved(&mut self) {
        self.model.mark_saved();
        self.saved_shortcuts = self.shortcuts.clone();
    }

    /// "Editar frases…" clicado no inspetor: `Some(Some(nome))` numa frase específica.
    pub fn take_edit_phrases(&mut self) -> Option<Option<String>> {
        self.edit_phrases.take()
    }

    #[cfg(test)]
    pub fn button_role_for_tests(&self, button: SideButton) -> &ButtonRole {
        self.model.button_role(button)
    }

    /// Para os testes: escolhe o item `index` do nível aberto, como um clique na vaga.
    #[cfg(test)]
    pub fn select_for_tests(&mut self, index: usize) {
        self.model.select(Some(index));
    }

    /// Pílulas do Estúdio que abrem `from` passam a abrir `to` (conjunto ou receita
    /// renomeado ou apagado na página do Estúdio).
    pub fn retarget_studio(&mut self, from: &StudioOpen, to: &StudioOpen) -> usize {
        self.model.retarget_studio(from, to)
    }

    pub fn set_studio_pill(
        &mut self,
        name: String,
        on: bool,
    ) -> Result<usize, menu_model::AddError> {
        self.model.set_studio_pill(name, on)
    }

    /// Desenha a página. Salvar fica só na barra comum da janela. `studio` dá os conjuntos e
    /// receitas que a pílula do Estúdio pode abrir (o rascunho da página do Estúdio).
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &ThemeCatalog,
        general: &str,
        studio: &StudioConfig,
        config: &mut Config,
    ) {
        self.refresh_themes(catalog);
        // Se um desfazer/refazer alterou o papel do botão ativo, sincroniza o menu aberto.
        if self.device == Device::Pad {
            self.model.show_main_menu();
        } else if self.active_mode() == ButtonMode::RadialMenu {
            self.model.sync_active_menu_for(self.button);
        }
        // O menu do controle usa o tema geral (o daemon o abre sem botão).
        let effective = match (self.device, self.button) {
            (Device::Pad, _) => None,
            (_, SideButton::Back) => self.model.button_themes.back.as_deref(),
            (_, SideButton::Forward) => self.model.button_themes.forward.as_deref(),
        }
        .unwrap_or(general)
        .to_owned();
        let effective = effective.as_str();
        let p = pal();
        self.capture_keys(ui.ctx());
        ui.scope(|ui| {
            apply_style(ui);
            egui::Panel::top("menu-header")
                .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin {
                    left: 0,
                    right: 0,
                    top: 0,
                    bottom: 10,
                }))
                .show(ui, |ui| self.header(ui));

            let pending =
                self.model.changes() + usize::from(self.shortcuts != self.saved_shortcuts);
            egui::Panel::bottom("menu-footer")
                .exact_size(48.0)
                .frame(
                    egui::Frame::new()
                        .fill(p.panel)
                        .inner_margin(egui::Margin::symmetric(0, 4)),
                )
                .show(ui, |ui| self.footer(ui, pending));

            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(p.panel).inner_margin(0))
                .show(ui, |ui| {
                    self.panels(ui, effective, general, studio, config);
                });
            self.confirm_dialog(ui);
        });
    }

    fn panels(
        &mut self,
        ui: &mut egui::Ui,
        effective: &str,
        general: &str,
        studio: &StudioConfig,
        config: &mut Config,
    ) {
        // Sobra para a sombra dura dos cartões não ser cortada na borda.
        let shadow = pal()
            .shadow
            .map_or(0.0, |s| f32::from(s.offset[0].max(s.offset[1])));
        let avail = ui.available_size() - Vec2::splat(shadow);
        // Margem interna e borda dos dois lados de cada cartão.
        let pad = 28.0 + 2.0 * pal().border_width;
        if avail.x <= NARROW_WIDTH {
            egui::ScrollArea::vertical()
                .id_salt("menu-narrow-scroll")
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    panel_card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.device_panel(ui, general, config);
                    });
                    ui.add_space(12.0);
                    panel_card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.center_panel(ui, general, true);
                    });
                    ui.add_space(12.0);
                    panel_card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.right_panel(ui, effective, general, studio, config, true);
                    });
                });
            return;
        }

        const GAP: f32 = 12.0;
        let left_w = (avail.x * 0.28).clamp(290.0, 348.0);
        let right_w = (avail.x * 0.30).clamp(300.0, 368.0);
        let center_w = (avail.x - left_w - right_w - GAP * 2.0).max(260.0);
        let height = avail.y.max(240.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;

            // Esquerda: mouse anotado + trilho de modos + tema do botão.
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    panel_card().show(ui, |ui| {
                        let inner = Vec2::new((left_w - pad).max(220.0), (height - pad).max(120.0));
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        egui::ScrollArea::vertical()
                            .id_salt("menu-mouse-scroll")
                            .show(ui, |ui| self.device_panel(ui, general, config));
                    });
                },
            );

            // Centro: menu radial (com caminho e vagas), cartão de uma ação ou atalho.
            ui.allocate_ui_with_layout(
                Vec2::new(center_w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    panel_card().show(ui, |ui| {
                        let inner =
                            Vec2::new((center_w - pad).max(200.0), (height - pad).max(120.0));
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        self.center_panel(ui, general, false);
                    });
                },
            );

            // Direita: inspetor do item + lista de ações com busca.
            ui.allocate_ui_with_layout(
                Vec2::new(right_w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    panel_card().show(ui, |ui| {
                        let inner =
                            Vec2::new((right_w - pad).max(200.0), (height - pad).max(120.0));
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        egui::ScrollArea::vertical()
                            .id_salt("menu-right-scroll")
                            .show(ui, |ui| {
                                self.right_panel(ui, effective, general, studio, config, false);
                            });
                    });
                },
            );
        });
    }

    /// Coluna esquerda conforme a aba.
    fn device_panel(&mut self, ui: &mut egui::Ui, general: &str, config: &mut Config) {
        match self.device {
            Device::Mouse => self.mouse_panel(ui, general),
            Device::Pad => self.pad_panel(ui, config),
        }
    }

    /// Coluna esquerda da aba Controle: o desenho do controle e os botões definidos, cada um
    /// com "Trocar" (grava apertando o botão no controle, como na seção do comportamento).
    fn pad_panel(&mut self, ui: &mut egui::Ui, config: &mut Config) {
        let p = pal();
        ui.label(
            egui::RichText::new("Botões do controle")
                .size(16.0)
                .family(egui::FontFamily::Name(p.font_title.into()))
                .color(p.text),
        );
        ui.add_space(8.0);
        let rows = crate::pad_section::binding_rows(config);
        let callouts = pad_callouts(&rows, self.model.menu());
        let drawing = ui
            .vertical_centered(|ui| widgets_menu::controller_drawing(ui, &callouts, self.pad_focus))
            .inner;
        let mut hovered = drawing.hovered;
        let mut record = None;
        if let Some(code) = drawing.clicked {
            if let Some(row) = rows.iter().find(|r| r.code == Some(code)) {
                record = Some(row.binding);
            } else if let Some(path) = self.model.menu().find_by_pad_button(code)
                && self.model.reveal(&path)
                && let Some(id) = self.model.selected().and_then(|i| self.model.id_of(i))
            {
                // O item pode estar em qualquer gaveta: abre o nível dele, seleciona e já
                // grava o botão novo.
                self.picker_open = false;
                self.cancel_recording();
                self.start_item_pad_recording(ui.ctx(), id);
            }
        }
        ui.add_space(10.0);
        for (i, row) in rows.iter().enumerate() {
            let tint = [p.accent, p.accent_2, p.danger][i];
            let (clicked, over) = pad_binding_row(ui, row, tint);
            if clicked {
                record = Some(row.binding);
            }
            if over && row.code.is_some() {
                hovered = row.code;
            }
            ui.add_space(6.0);
        }
        if let Some(binding) = record {
            let ctx = ui.ctx().clone();
            match binding {
                crate::pad_section::Binding::Trigger => {
                    crate::pad_section::start_trigger_recording(&ctx);
                }
                crate::pad_section::Binding::Switcher => {
                    crate::pad_section::start_switcher_recording(&ctx, config.gamepad.trigger);
                }
                crate::pad_section::Binding::Toggle => {
                    crate::pad_mouse_section::start_toggle_recording(&ctx);
                }
            }
        }
        // O foco vale no quadro seguinte (o desenho já foi pintado); um quadro a mais só
        // quando ele muda.
        if hovered != self.pad_focus {
            self.pad_focus = hovered;
            ui.ctx().request_repaint();
        }
        ui.label(
            egui::RichText::new(
                "Ao trocar, aperte o botão no controle. O resultado e os avisos aparecem em \
                 Comportamento do controle.",
            )
            .size(12.0)
            .color(p.muted),
        );
    }

    /// Coluna esquerda: mouse anotado, trilho de 3 modos e seletor de tema do botão.
    fn mouse_panel(&mut self, ui: &mut egui::Ui, general: &str) {
        let forward_sentence =
            menu_model::button_sentence(self.model.button_role(SideButton::Forward), &self.entries);
        let back_sentence =
            menu_model::button_sentence(self.model.button_role(SideButton::Back), &self.entries);

        let mut selected = self.button;
        if widgets_menu::annotated_mouse(ui, &mut selected, &forward_sentence, &back_sentence) {
            self.select_button(selected);
        }

        ui.add_space(6.0);
        let mut ms = self.model.long_press_ms();
        let active = widgets_menu::long_press_control(ui, &mut self.long_press, &mut ms);
        self.model.set_long_press_ms(ms);
        if !active {
            self.model.end_long_press();
        }

        ui.add_space(10.0);
        let current_mode = menu_model::button_mode(self.model.button_role(self.button)).map(|m| {
            if let Some((btn, ov)) = self.mode_override
                && btn == self.button
            {
                ov
            } else {
                m
            }
        });
        if let Some(chosen) = widgets_menu::button_mode_rail(ui, current_mode) {
            self.switch_mode(chosen);
        }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            self.button_theme_picker(ui, general);
        });
    }

    /// Coluna central: depende do modo do botão escolhido.
    fn center_panel(&mut self, ui: &mut egui::Ui, general: &str, narrow: bool) {
        match self.active_mode() {
            ButtonMode::RadialMenu => {
                let compact = narrow || ui.available_width() < 460.0;
                self.breadcrumb_bar(ui, general, compact);
                ui.add_space(8.0);
                self.preview_panel(ui, narrow);
            }
            ButtonMode::Action => {
                self.single_action_panel(ui);
            }
            ButtonMode::Keys => {
                self.shortcut_panel(ui);
            }
        }
    }

    /// Cartão central do modo "Uma ação".
    fn single_action_panel(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        let role = self.model.button_role(self.button).clone();
        let (title, icon, category, desc) = match &role {
            ButtonRole::Action { action } => (
                menu_model::action_label(action, &self.entries),
                menu_model::action_icon(action, &self.entries),
                menu_model::action_category(action, &self.entries),
                default_description(action),
            ),
            ButtonRole::Dictation {
                mode: Some(DictationMode::Plain),
            } => (
                "Ditado sem IA".into(),
                Some("text-plain"),
                Category::Dictation,
                "Cola o texto como foi falado, sem nada sair do computador.".into(),
            ),
            ButtonRole::Dictation { mode: Some(m) } if m.is_voice_edit() => (
                "Editar por voz".into(),
                Some("audio-input-microphone"),
                Category::Ai,
                "Edita o texto selecionado falando o pedido à IA.".into(),
            ),
            ButtonRole::Dictation { .. } => (
                "Ditado com IA".into(),
                Some("audio-input-microphone"),
                Category::Dictation,
                "Escreve o que você fala onde está o cursor, revisado pela IA.".into(),
            ),
            _ => (
                "Nenhuma ação".into(),
                Some("applications-other"),
                Category::Apps,
                "Escolha uma ação na lista ao lado.".into(),
            ),
        };
        let tint = widgets_menu::category_color(category, p);

        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            let card_w = ui.available_width().clamp(200.0, 420.0);
            inner_card().inner_margin(24).show(ui, |ui| {
                ui.set_width((card_w - 48.0).max(160.0));
                ui.vertical_centered(|ui| {
                    let (icon_box, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                    ui.painter().rect_filled(icon_box, 16.0, p.panel);
                    ui.painter().rect_stroke(
                        icon_box,
                        16.0,
                        Stroke::new(p.border_width, p.border),
                        StrokeKind::Inside,
                    );
                    paint_icon(
                        &mut self.icons,
                        ui.painter(),
                        icon_box.shrink(14.0),
                        icon,
                        &title,
                        tint,
                    );
                    ui.add_space(14.0);
                    ui.label(
                        egui::RichText::new(shown(&title))
                            .size(18.0)
                            .variation("wght", 650.0)
                            .color(p.text),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("Segurar o botão faz só isso, sem abrir menu")
                            .size(13.0)
                            .color(p.muted),
                    );
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(shown(&desc)).size(12.0).color(p.muted));
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new("Escolha a ação na lista ao lado.")
                            .size(12.0)
                            .color(p.muted),
                    );
                });
            });
        });
    }

    /// Painel central do modo "Atalho": campo grande, fichas prontas e linha de ajuda.
    fn shortcut_panel(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        let mut combo = self.model.button_combo_text(self.button);
        let problem = self.model.button_combo_problem(self.button);
        let current_trimmed = combo.trim().to_owned();

        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            let card_w = ui.available_width().clamp(200.0, 440.0);
            inner_card().inner_margin(20).show(ui, |ui| {
                ui.set_width((card_w - 40.0).max(160.0));
                ui.label(
                    egui::RichText::new("Atalho de teclado")
                        .size(15.0)
                        .variation("wght", 600.0)
                        .color(p.text),
                );
                ui.add_space(10.0);

                let field = widgets_menu::shortcut_combo_field(
                    ui,
                    ("d1-shortcut-field", self.button),
                    &mut combo,
                    problem.is_some(),
                );
                if field.changed() {
                    self.model.set_button_combo(self.button, &combo);
                }
                if field.lost_focus() {
                    self.model.end_typing();
                }

                if let Some(reason) = problem {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(reason).size(12.0).color(p.danger_text));
                }

                ui.add_space(10.0);
                let target = Recording::Shortcut(self.button);
                let recording = self.recording == Some(target);
                let label = if recording {
                    "Cancelar gravação"
                } else {
                    "Gravar atalho"
                };
                if widgets::button_36_full(ui, label, Button36Kind::Secondary).clicked() {
                    if recording {
                        self.cancel_recording();
                    } else {
                        self.start_recording(target);
                    }
                }
                if recording {
                    let help = if self.record_hint {
                        "Essa tecla não pode ser usada. Aperte outra, ou Esc para cancelar."
                    } else {
                        "Aperte a combinação nesta janela. Esc cancela. O que o sistema \
                         captura (como Alt+Tab) está nas fichas ou pode ser digitado."
                    };
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(help).size(12.0).color(p.muted));
                }

                ui.add_space(14.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(8.0);
                    let recorded = self.shortcuts.clone();
                    for preset in menu_model::KEY_PRESETS
                        .iter()
                        .copied()
                        .chain(recorded.iter().map(String::as_str))
                    {
                        let active = current_trimmed.eq_ignore_ascii_case(preset);
                        if widgets_menu::shortcut_preset_chip(ui, preset, active).clicked() {
                            self.model.set_button_combo(self.button, preset);
                            self.model.end_typing();
                        }
                    }
                });

                if toolbox_core::action::is_window_switch_combo(&current_trimmed) {
                    ui.add_space(10.0);
                    let mut on = self.model.window_to_mouse_monitor();
                    if inline_switch(ui, &mut on, "Trazer a janela para o monitor do mouse")
                        .changed()
                    {
                        self.model.set_window_to_mouse_monitor(on);
                    }
                }

                ui.add_space(14.0);
                ui.label(
                    egui::RichText::new(
                        "Segurar o botão aperta esta combinação uma vez, sem prender o mouse.",
                    )
                    .size(12.0)
                    .color(p.muted),
                );

                // Bloco próprio da Task 12 (`win_switcher.rs`, prefixo `win_`).
                if toolbox_core::action::is_window_switch_combo(&current_trimmed) {
                    let current_switcher = self.model.button_window_switcher(self.button);
                    if let Some(chosen) =
                        crate::win_switcher::win_switcher_block(ui, current_switcher)
                    {
                        self.model.set_button_window_switcher(self.button, chosen);
                    }
                }
            });
        });
    }

    /// Coluna direita: inspetor do item no alto e lista de ações com busca embaixo.
    fn right_panel(
        &mut self,
        ui: &mut egui::Ui,
        effective: &str,
        general: &str,
        studio: &StudioConfig,
        config: &mut Config,
        narrow: bool,
    ) {
        let mode = self.active_mode();
        if mode == ButtonMode::RadialMenu {
            self.inspector(ui, effective, general, studio);
            ui.add_space(12.0);
            section_divider(ui);
            ui.add_space(12.0);
        }
        if self.device == Device::Pad {
            let p = pal();
            ui.label(
                egui::RichText::new("Comportamento do controle")
                    .size(16.0)
                    .family(egui::FontFamily::Name(p.font_title.into()))
                    .color(p.text),
            );
            ui.add_space(6.0);
            // Com os menus do editor no lugar dos salvos (devolvidos logo depois).
            self.model.swap_menus_with(config);
            crate::pad_section::pad_section(ui, config);
            crate::pad_mouse_section::pad_mouse_section(ui, config);
            self.model.swap_menus_with(config);
            ui.add_space(12.0);
            section_divider(ui);
            ui.add_space(12.0);
        }
        self.catalog_panel(ui, narrow, mode);
    }

    fn preview_panel(&mut self, ui: &mut egui::Ui, narrow: bool) {
        if self.view == View::Radial {
            self.radial(ui, narrow);
        } else if narrow {
            self.list(ui);
        } else {
            egui::ScrollArea::vertical()
                .id_salt("menu-list-scroll")
                .show(ui, |ui| self.list(ui));
        }
    }

    fn refresh_themes(&mut self, catalog: &ThemeCatalog) {
        self.themes = catalog
            .names()
            .filter_map(|(name, _)| {
                let theme = catalog.resolve(name).ok()?;
                Some(ThemeChoice {
                    name: name.to_owned(),
                    title: theme.title.clone(),
                    accent: color(theme.palette.accent),
                    background: color(theme.palette.background),
                    surface: color(theme.palette.surface),
                })
            })
            .collect();
    }

    /// Cartões da grade de tema: "Herdar" (escolha `None`) primeiro, com a cor do tema que
    /// viria de cima, depois cada tema do catálogo.
    fn theme_cards(&self, inherited: &str) -> Vec<(Option<&str>, String, Color32)> {
        std::iter::once((
            None,
            format!("Herdar ({})", self.theme_title(inherited)),
            self.theme_accent(inherited).unwrap_or(pal().muted),
        ))
        .chain(
            self.themes
                .iter()
                .map(|theme| (Some(theme.name.as_str()), theme.title.clone(), theme.accent)),
        )
        .collect()
    }

    fn theme_preview_colors(&self, name: &str) -> (Color32, Color32, Color32) {
        self.themes
            .iter()
            .find(|t| t.name == name)
            .map_or((pal().panel, pal().surface, pal().accent), |t| {
                (t.background, t.surface, t.accent)
            })
    }

    /// Seletor ancorado de temas em 1 ou 2 colunas, rolável, com raio 12, hover, seleção e foco.
    fn theme_picker_popup(
        &self,
        ui: &mut egui::Ui,
        choice: &mut Option<String>,
        inherited: &str,
        origin_hint: &str,
    ) -> bool {
        let p = pal();
        let mut changed = false;
        let width = ui.available_width().clamp(240.0, 320.0);
        let cols = if width >= 270.0 { 2 } else { 1 };
        let card_w = if cols == 2 {
            (width - 10.0) / 2.0
        } else {
            width
        };
        let cards = self.theme_cards(inherited);
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Grid::new(ui.scope_id().with("theme-popup-grid"))
                    .num_columns(cols)
                    .spacing(Vec2::splat(8.0))
                    .show(ui, |ui| {
                        for (index, (name, title, accent)) in cards.into_iter().enumerate() {
                            let selected = choice.as_deref() == name;
                            let (bg, surf, acc) =
                                self.theme_preview_colors(name.unwrap_or(inherited));
                            let (rect, response) =
                                ui.allocate_exact_size(Vec2::new(card_w, 60.0), Sense::click());
                            let fill = if selected { p.surface_2 } else { p.surface };
                            ui.painter().rect_filled(rect, 12.0, fill);
                            if response.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    12.0,
                                    window_style::hover_overlay(&p),
                                );
                            }
                            let border_stroke = if response.has_focus() {
                                window_style::focus_stroke(&p)
                            } else if selected {
                                Stroke::new(2.0, p.accent_ink)
                            } else {
                                Stroke::new(p.border_width, p.border)
                            };
                            ui.painter()
                                .rect_stroke(rect, 12.0, border_stroke, StrokeKind::Inside);

                            // Miniatura com as cores do tema radial.
                            let swatch = Rect::from_min_size(
                                rect.min + Vec2::new(10.0, 10.0),
                                Vec2::new(34.0, 22.0),
                            );
                            if name.is_some() {
                                ui.painter().rect_filled(swatch, 6.0, bg);
                                ui.painter().rect_filled(swatch.shrink(4.0), 4.0, surf);
                                ui.painter().circle_filled(swatch.center(), 4.0, acc);
                            } else {
                                ui.painter().rect_stroke(
                                    swatch,
                                    6.0,
                                    Stroke::new(1.5, accent),
                                    StrokeKind::Inside,
                                );
                                ui.painter().circle_filled(swatch.center(), 4.0, accent);
                            }

                            let label_rect = Rect::from_min_max(
                                Pos2::new(swatch.right() + 8.0, rect.top() + 8.0),
                                Pos2::new(rect.right() - 8.0, rect.top() + 30.0),
                            );
                            paint_truncated(ui, label_rect, &title, 12.5, p.text, selected);
                            let sub = if name.is_none() {
                                origin_hint
                            } else if selected {
                                "Ativo"
                            } else {
                                "Tema próprio"
                            };
                            let sub_rect = Rect::from_min_max(
                                Pos2::new(rect.left() + 10.0, rect.bottom() - 22.0),
                                Pos2::new(rect.right() - 8.0, rect.bottom() - 6.0),
                            );
                            paint_truncated(ui, sub_rect, sub, 11.0, p.muted, false);

                            let response = response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(&title);
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(Role::Button, true, selected, &title)
                            });
                            if response.clicked() {
                                *choice = name.map(str::to_owned);
                                changed = true;
                                ui.close();
                            }
                            if index % cols == cols - 1 {
                                ui.end_row();
                            }
                        }
                    });
            });
        changed
    }

    fn theme_title<'a>(&'a self, name: &'a str) -> &'a str {
        self.themes
            .iter()
            .find(|t| t.name == name)
            .map_or(name, |t| t.title.as_str())
    }

    fn theme_accent(&self, name: &str) -> Option<Color32> {
        self.themes
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.accent)
    }

    // --------------------------------------------------------------------------------------
    // Topo: título e utilitários do modo radial (sem cabeçalho de abas — o mouse fica à esquerda)
    // --------------------------------------------------------------------------------------

    fn header(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        let avail_w = ui.available_width();
        let compact = avail_w < 780.0;
        let show_utils = self.active_mode() == ButtonMode::RadialMenu;

        if compact {
            self.header_title(ui);
            if show_utils {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    self.header_utilities(ui);
                });
            }
        } else {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((avail_w - 320.0).max(200.0));
                    self.header_title(ui);
                });
                if show_utils {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.header_utilities(ui);
                    });
                }
            });
        }
        ui.add_space(8.0);
        let y = ui.cursor().top();
        ui.painter()
            .hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
    }

    fn header_title(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Menu")
                    .size(26.0)
                    .variation("wght", 600.0)
                    .color(p.text),
            );
            ui.add_space(10.0);
            if let Some(device) = widgets_menu::device_tabs(ui, self.device) {
                self.show_device(device);
            }
        });
        ui.label(
            egui::RichText::new(match self.device {
                Device::Mouse => {
                    "O menu que abre pelos botões laterais. Cada item pode ter uma tecla."
                }
                Device::Pad => {
                    "O menu que abre pelo controle. Cada item pode ter um botão próprio."
                }
            })
            .size(12.5)
            .color(p.muted),
        );
    }

    fn header_utilities(&mut self, ui: &mut egui::Ui) {
        widgets::segmented(
            ui,
            "menu-view-mode",
            &mut self.view,
            &[(View::Radial, "Radial"), (View::List, "Lista")],
        );
        ui.add_space(10.0);
        let mut show = self.model.show_descriptions();
        if inline_switch(ui, &mut show, "Descrições")
            .on_hover_text(
                "Mostrar descrições: frase ao lado do item em foco no menu, dizendo o que ele faz.",
            )
            .changed()
        {
            self.model.set_show_descriptions(show);
        }
    }

    fn button_theme_picker(&mut self, ui: &mut egui::Ui, general: &str) {
        let p = pal();
        let mut choice = match self.button {
            SideButton::Back => self.model.button_themes.back.clone(),
            SideButton::Forward => self.model.button_themes.forward.clone(),
        };
        let before = choice.clone();
        let effective_name = choice.as_deref().unwrap_or(general);
        let effective_title = self.theme_title(effective_name).to_owned();
        let display = match &choice {
            Some(_) => effective_title.clone(),
            None => format!("Geral ({effective_title})"),
        };
        let dot_color = self.theme_accent(effective_name).unwrap_or(p.accent);
        let accessible = format!("Tema deste botão: {display}");

        ui.label(
            egui::RichText::new("Tema deste botão:")
                .size(12.0)
                .color(p.muted),
        );
        let trigger = theme_selector_button(ui, &display, dot_color, &accessible, false);
        egui::Popup::menu(&trigger).frame(popup_frame()).show(|ui| {
            self.theme_picker_popup(ui, &mut choice, general, "Segue o tema geral");
        });

        if choice != before {
            self.model.set_button_theme(self.button, choice);
        }
    }

    fn breadcrumb_bar(&mut self, ui: &mut egui::Ui, general: &str, compact: bool) {
        let p = pal();
        let crumbs = self.model.crumbs();
        let last = crumbs.len().saturating_sub(1);
        let in_drawer = !self.model.path().is_empty();
        let mut target_depth: Option<usize> = None;

        let mut go_back = false;
        let draw_crumbs =
            |ui: &mut egui::Ui, target_depth: &mut Option<usize>, go_back: &mut bool| {
                if in_drawer {
                    if widgets::button_36(ui, "« Voltar", Button36Kind::Secondary).clicked() {
                        *go_back = true;
                    }
                    ui.add_space(4.0);
                }
                for (depth, name) in crumbs.iter().enumerate() {
                    if depth > 0 {
                        ui.label(egui::RichText::new("»").size(14.0).color(p.muted));
                    }
                    let current = depth == last;
                    if current {
                        ui.label(
                            egui::RichText::new(shown(name))
                                .size(16.0)
                                .variation("wght", 700.0)
                                .color(p.text),
                        );
                    } else if breadcrumb_link(ui, &shown(name)).clicked() {
                        *target_depth = Some(depth);
                    }
                }
            };

        let draw_right = |ui: &mut egui::Ui, used: usize, notice: &str, notice_err: bool| {
            slots_pill(ui, used);
            if !notice.is_empty() {
                ui.add_space(8.0);
                let ink = if notice_err {
                    p.danger_text
                } else {
                    success_color(p)
                };
                ui.label(egui::RichText::new(shown(notice)).size(12.0).color(ink));
            }
        };

        if compact {
            ui.horizontal_wrapped(|ui| draw_crumbs(ui, &mut target_depth, &mut go_back));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                draw_right(ui, self.model.used(), &self.notice, self.notice_is_error);
            });
        } else {
            ui.horizontal(|ui| {
                draw_crumbs(ui, &mut target_depth, &mut go_back);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_right(ui, self.model.used(), &self.notice, self.notice_is_error);
                });
            });
        }

        if in_drawer {
            let theme = self.model.level_theme(general).to_owned();
            let own = self.model.open_drawer_own_theme().is_some();
            ui.label(
                egui::RichText::new(format!(
                    "Tema desta gaveta: {}{}",
                    self.theme_title(&theme),
                    if own { "" } else { " (herdado)" }
                ))
                .size(12.0)
                .color(p.muted),
            );
        }

        if go_back {
            self.model.back();
            self.picker_open = false;
        } else if let Some(depth) = target_depth {
            self.model.go_to(depth);
            self.picker_open = false;
        }
    }

    // --------------------------------------------------------------------------------------
    // Lista de ações com busca (linhas de 36 px, ícone na cor da categoria)
    // --------------------------------------------------------------------------------------

    fn catalog_panel(&mut self, ui: &mut egui::Ui, narrow: bool, mode: ButtonMode) {
        let p = pal();
        ui.label(
            egui::RichText::new("Catálogo")
                .size(14.0)
                .variation("wght", 700.0)
                .color(p.text),
        );
        ui.add_space(8.0);

        // A seção de apps instalados tem a própria busca.
        let (search_id, search_text, search_hint) = if self.apps.is_open() {
            (
                "menu-apps-search",
                &mut self.apps.query,
                "Buscar app instalado",
            )
        } else {
            ("menu-catalog-search", &mut self.query, "Buscar ação ou app")
        };
        let search_resp =
            widgets::field_36(ui, search_id, search_text, search_hint, search_hint, 36.0);
        if std::mem::take(&mut self.focus_catalog_search) {
            search_resp.request_focus();
            search_resp.scroll_to_me(Some(egui::Align::Center));
        }

        let single_action_mode = mode != ButtonMode::RadialMenu;
        if single_action_mode && self.category == Some(Category::Drawers) {
            self.category = None;
        }

        ui.add_space(8.0);
        // Trilho de filtros de categoria com opções de 28 px e margem de 3 px.
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(p.border_width, p.border))
            .corner_radius(9)
            .inner_margin(3)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(3.0);
                    let apps_open = self.apps.is_open();
                    if filter_chip(ui, "Tudo", !apps_open && self.category.is_none()).clicked() {
                        self.category = None;
                        self.apps.close();
                    }
                    for category in Category::ALL {
                        if single_action_mode && category == Category::Drawers {
                            continue;
                        }
                        let active = !apps_open && self.category == Some(category);
                        if filter_chip(ui, category.label(), active).clicked() {
                            self.category = Some(category);
                            self.apps.close();
                        }
                    }
                    if filter_chip(ui, apps_list::APPS_CHIP, apps_open).clicked() {
                        self.apps.open();
                    }
                });
            });

        let full = !single_action_mode && self.model.is_full();
        if full {
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(p.surface_2)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(
                            "8 de 8 vagas usadas: tire um item ou abra uma gaveta.",
                        )
                        .size(11.5)
                        .color(p.muted),
                    );
                });
        }

        ui.add_space(8.0);
        if self.apps.is_open() {
            self.apps_section(ui, narrow, full, single_action_mode);
            return;
        }
        let mut chosen = None;
        let current_action = match self.model.button_role(self.button) {
            ButtonRole::Action { action } => Some(action.clone()),
            _ => None,
        };
        let found: Vec<CatalogEntry> =
            menu_model::search(&self.entries, self.category, &self.query)
                .into_iter()
                .filter(|e| !single_action_mode || !matches!(e.kind, EntryKind::Drawer))
                .cloned()
                .collect();

        let render_list = |ui: &mut egui::Ui,
                           icons: &mut IconCache,
                           chosen: &mut Option<CatalogEntry>,
                           query: &mut String,
                           category: &mut Option<Category>| {
            if found.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("Nenhuma ação encontrada")
                        .size(12.5)
                        .color(p.muted),
                );
                ui.add_space(6.0);
                if widgets::button_36(ui, "Limpar filtros", Button36Kind::Secondary).clicked() {
                    query.clear();
                    *category = None;
                }
                return;
            }
            let mut last_group: Option<Category> = None;
            for entry in &found {
                if last_group != Some(entry.category) {
                    if last_group.is_some() {
                        ui.add_space(8.0);
                    }
                    ui.label(
                        egui::RichText::new(entry.category.label().to_uppercase())
                            .size(11.0)
                            .variation("wght", 700.0)
                            .color(p.muted),
                    );
                    ui.add_space(2.0);
                    last_group = Some(entry.category);
                }
                let is_active_single = single_action_mode
                    && matches!(&entry.kind, EntryKind::Action(a) if current_action.as_ref() == Some(a));
                if catalog_row(ui, icons, entry, full, single_action_mode, is_active_single) {
                    *chosen = Some(entry.clone());
                }
            }
        };

        if narrow {
            egui::ScrollArea::vertical()
                .id_salt("menu-catalog-scroll-narrow")
                .max_height(320.0)
                .show(ui, |ui| {
                    render_list(
                        ui,
                        &mut self.icons,
                        &mut chosen,
                        &mut self.query,
                        &mut self.category,
                    );
                });
        } else {
            render_list(
                ui,
                &mut self.icons,
                &mut chosen,
                &mut self.query,
                &mut self.category,
            );
        }

        if let Some(entry) = chosen {
            if single_action_mode {
                if let EntryKind::Action(ref action) = entry.kind {
                    self.mode_override = Some((self.button, ButtonMode::Action));
                    self.model.set_button_action(self.button, action.clone());
                    self.notice = format!("\"{}\" definido para o botão.", entry.item_name());
                    self.notice_is_error = false;
                }
            } else {
                self.add(&entry);
            }
        }
    }

    fn apps_section(&mut self, ui: &mut egui::Ui, narrow: bool, full: bool, single: bool) {
        let tint = widgets_menu::category_color(Category::Apps, pal());
        let apps = &mut self.apps;
        let icons = &mut self.icons;
        let mut list =
            |ui: &mut egui::Ui| apps_list::apps_panel(ui, apps, icons, tint, full, single);
        let chosen = if narrow {
            egui::ScrollArea::vertical()
                .id_salt("menu-apps-scroll-narrow")
                .max_height(320.0)
                .show(ui, list)
                .inner
        } else {
            list(ui)
        };
        if let Some(app) = chosen {
            self.apps_add(&app, single);
        }
    }

    /// Segundo clique: o app vira a ação do botão ou um item na próxima vaga.
    fn apps_add(&mut self, app: &AppEntry, single: bool) {
        if single {
            self.mode_override = Some((self.button, ButtonMode::Action));
            let action = toolbox_core::Action::Launch {
                command: app.command.clone(),
            };
            self.model.set_button_action(self.button, action);
            self.notice = format!("\"{}\" definido para o botão.", app.name);
        } else {
            let icon = app.icon.as_deref();
            let icon = icon.unwrap_or(apps_list::APPS_GENERIC_ICON);
            let Ok(index) = self.model.add_app(&app.name, icon, app.command.clone()) else {
                self.notice = "Este nível já tem 8 itens; tire um ou use uma gaveta.".into();
                self.notice_is_error = true;
                return;
            };
            self.notice = format!("\"{}\" entrou na vaga {}.", app.name, index + 1);
            self.picker_open = false;
        }
        self.notice_is_error = false;
        self.apps.clear_selection();
    }

    fn add(&mut self, entry: &CatalogEntry) {
        match self.model.add(entry) {
            Ok(index) => {
                // O nome que o item recebeu: o da gaveta pronta ou o de "Gaveta nova".
                let name = &self.model.level()[index].label;
                self.notice = format!("\"{name}\" entrou na vaga {}.", index + 1);
                self.notice_is_error = false;
                self.picker_open = false;
            }
            Err(menu_model::AddError::Full) => {
                self.notice = "Este nível já tem 8 itens; tire um ou use uma gaveta.".into();
                self.notice_is_error = true;
            }
        }
    }

    // --------------------------------------------------------------------------------------
    // Prévia · Radial
    // --------------------------------------------------------------------------------------

    fn radial(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let p = pal();
        let available = ui.available_size();
        let max_side = if narrow { 360.0 } else { 520.0 };
        let avail_h = if narrow {
            max_side
        } else {
            (available.y - 26.0).max(240.0)
        };
        let side = available.x.min(avail_h).clamp(240.0, max_side);
        let width = available.x.max(side);
        // Sobra por fora das vagas para os selos de tecla e de botão do controle.
        let k = (side / RADIAL_SIDE)
            .min((width / 2.0 - BADGE_ROOM.x) / (RING_RADIUS + SLOT_SIZE.x / 2.0))
            .min((side / 2.0 - BADGE_ROOM.y) / (RING_RADIUS + SLOT_SIZE.y / 2.0))
            .max(0.4);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, side), Sense::hover());
        let center = rect.center();
        let painter = ui.painter_at(rect);

        let ring: Vec<Pos2> = (0..=96)
            .map(|i| {
                let a = i as f32 / 96.0 * std::f32::consts::TAU;
                center + Vec2::new(a.cos(), a.sin()) * RING_RADIUS * k
            })
            .collect();
        painter.extend(egui::Shape::dashed_line(
            &ring,
            Stroke::new(1.0, p.border),
            4.0,
            4.0,
        ));

        let level: Vec<MenuItem> = self.model.level().to_vec();
        let selected = self.model.selected();
        let pointer_pos = ui.input(|i| i.pointer.interact_pos());
        let pointer_released = ui.input(|i| i.pointer.any_released());
        let mut clicked = None;
        let mut opened = None;
        let mut reveal_catalog = false;
        let mut swapped: Option<(usize, usize)> = None;
        // Pílulas "dentro:" das gavetas, registradas depois das vagas para ganhar o clique.
        let mut inside_pills: Vec<(usize, Rect, menu_model::Inside, String)> = Vec::new();

        for slot in 0..MAX_ITEMS_PER_LEVEL {
            let a = slot as f32 * std::f32::consts::FRAC_PI_4;
            let middle = center + Vec2::new(a.sin(), -a.cos()) * RING_RADIUS * k;
            let slot_rect = Rect::from_center_size(middle, SLOT_SIZE * k);
            let id = ui.make_persistent_id(("menu-slot", slot));
            let item = level.get(slot);
            let sense = if item.is_some() {
                Sense::click_and_drag()
            } else {
                Sense::click()
            };
            let response = ui.interact(slot_rect, id, sense);
            let label = match item {
                Some(item) if is_drawer(item) => format!("{}, gaveta", item.label),
                Some(item) => item.label.clone(),
                None => format!("Vaga livre {}", slot + 1),
            };
            response.widget_info(|| {
                egui::WidgetInfo::selected(Role::Button, true, selected == Some(slot), &label)
            });

            let Some(item) = item else {
                // Vaga livre: contorno arredondado de raio 12, hover em surface_2, foco 2 px.
                if response.hovered() {
                    painter.rect_filled(slot_rect, CornerRadius::same(12), p.surface_2);
                }
                let border = if response.has_focus() {
                    window_style::focus_stroke(&p)
                } else {
                    Stroke::new(1.0, p.border)
                };
                painter.rect_stroke(
                    slot_rect,
                    CornerRadius::same(12),
                    border,
                    StrokeKind::Inside,
                );
                painter.text(
                    slot_rect.center() - Vec2::new(0.0, 8.0 * k),
                    Align2::CENTER_CENTER,
                    "+",
                    FontId::proportional(20.0 * k),
                    p.muted,
                );
                painter.text(
                    slot_rect.center() + Vec2::new(0.0, 14.0 * k),
                    Align2::CENTER_CENTER,
                    "vaga livre",
                    FontId::proportional(11.0),
                    p.muted,
                );
                let response = response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(
                        "Clique para escolher uma ação no catálogo (entra na próxima vaga).",
                    );
                if response.clicked() {
                    reveal_catalog = true;
                }
                continue;
            };

            let on = selected == Some(slot);
            let draft = self.model.has_draft(slot);
            let highlight = item.highlight.and_then(|h| h.color).map(color);
            let hovered = response.hovered();
            let drag_target = self.radial_drag.is_some_and(|from| {
                from != slot && pointer_pos.is_some_and(|pt| slot_rect.contains(pt))
            });

            // Fundo base surface; seleção usa selected_overlay e hover usa hover_overlay (distintos).
            painter.rect_filled(slot_rect, CornerRadius::same(12), p.surface);
            if on {
                painter.rect_filled(
                    slot_rect,
                    CornerRadius::same(12),
                    window_style::selected_overlay(&p),
                );
            }
            if hovered {
                painter.rect_filled(
                    slot_rect,
                    CornerRadius::same(12),
                    window_style::hover_overlay(&p),
                );
            }

            let stroke = if response.has_focus() || drag_target {
                window_style::focus_stroke(&p)
            } else if on {
                Stroke::new(2.0, p.accent_ink)
            } else if draft {
                Stroke::new(2.0, p.danger)
            } else {
                Stroke::new(1.0, highlight.unwrap_or(p.border))
            };
            painter.rect_stroke(
                slot_rect,
                CornerRadius::same(12),
                stroke,
                StrokeKind::Inside,
            );

            // Erro sinalizado separadamente sem esconder a seleção.
            if draft {
                painter.circle_filled(
                    Pos2::new(slot_rect.right() - 9.0, slot_rect.top() + 9.0),
                    4.0,
                    p.danger,
                );
            }

            let icon_color = highlight.unwrap_or(if on { p.accent } else { p.text });
            paint_item_icon(
                &mut self.icons,
                &painter,
                Rect::from_center_size(
                    slot_rect.center() - Vec2::new(0.0, 18.0 * k),
                    Vec2::splat(24.0 * k),
                ),
                item,
                icon_color,
            );
            let name = fit(&painter, &item.label, 12.0, SLOT_SIZE.x * k - 12.0);
            painter.text(
                slot_rect.center() + Vec2::new(0.0, 4.0 * k),
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(12.0),
                p.text,
            );
            if is_drawer(item) {
                let y = slot_rect.center().y + 25.0 * k;
                if let Some(theme_name) = item.theme.as_deref() {
                    let theme_title = self.theme_title(theme_name).to_owned();
                    let theme_accent = self.theme_accent(theme_name).unwrap_or(p.accent);
                    widgets_menu::drawer_theme_tag(
                        &painter,
                        slot_rect.center().x,
                        y,
                        (slot_rect.width() - 8.0).max(56.0),
                        &theme_title,
                        theme_accent,
                    );
                } else {
                    let count = count_label(item.items.len());
                    let width = painter
                        .layout_no_wrap(count.clone(), FontId::proportional(11.0), p.muted)
                        .size()
                        .x;
                    let left = slot_rect.center().x - (width + 11.0) / 2.0;
                    painter.circle_filled(Pos2::new(left + 3.5, y), 3.0, p.muted);
                    painter.text(
                        Pos2::new(left + 11.0, y),
                        Align2::LEFT_CENTER,
                        count,
                        FontId::proportional(11.0),
                        p.muted,
                    );
                }
            }

            let badges = menu_model::item_badges(item, self.device);
            widgets_menu::paint_slot_badges(
                &ui.painter().with_clip_rect(ui.clip_rect()),
                slot_rect,
                slot,
                &badges,
                rect,
            );
            if let Some(inside) = menu_model::inside_shortcuts(item, self.device) {
                let pill = widgets_menu::inside_pill_layout(
                    &painter,
                    slot_rect,
                    slot,
                    &inside,
                    rect.intersect(ui.clip_rect()),
                );
                inside_pills.push((slot, pill, inside, item.label.clone()));
            }

            let tip = if is_drawer(item) {
                format!(
                    "{} — Clique para editar; clique duplo abre a gaveta.",
                    shown(&item.label)
                )
            } else if draft {
                format!(
                    "{} — Os ajustes desta ação estão incompletos: corrija para salvar.",
                    shown(&item.label)
                )
            } else {
                format!(
                    "{} — Clique para editar; arraste para trocar.",
                    shown(&item.label)
                )
            };
            // Os atalhos por extenso (o selo pode ganhar reticências).
            let tip = match badges.iter().map(|b| b.text.as_str()).collect::<Vec<_>>() {
                shortcuts if shortcuts.is_empty() => tip,
                shortcuts => format!("{tip}\nAtalhos: {}", shortcuts.join(" · ")),
            };
            let response = response
                .on_hover_cursor(if self.radial_drag.is_some() {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::PointingHand
                })
                .on_hover_text(tip);

            if response.drag_started() {
                self.radial_drag = Some(slot);
            }
            if drag_target
                && pointer_released
                && let Some(from) = self.radial_drag
            {
                swapped = Some((from, slot));
            }
            if response.clicked() {
                clicked = Some(Some(slot));
            }
            if response.double_clicked() && is_drawer(item) {
                opened = Some(slot);
            }
        }

        if pointer_released {
            self.radial_drag = None;
        }

        let pill_painter = ui.painter().with_clip_rect(ui.clip_rect());
        for (slot, pill, inside, label) in &inside_pills {
            let response = ui.interact(
                *pill,
                ui.make_persistent_id(("menu-inside", *slot)),
                Sense::click(),
            );
            widgets_menu::paint_inside_pill(&pill_painter, *pill, inside, response.hovered());
            let accessible = format!("Atalhos dentro de {label}");
            response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &accessible));
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(&inside.tooltip)
                .clicked()
            {
                opened = Some(*slot);
            }
        }

        // Centro: apenas capacidade e nome do nível (ou convite no nível vazio). Voltar fica no caminho.
        painter.circle_filled(center, HUB_RADIUS * k, p.surface);
        painter.circle_stroke(center, HUB_RADIUS * k, Stroke::new(1.0, p.border));
        if level.is_empty() {
            painter.text(
                center - Vec2::new(0.0, 6.0 * k),
                Align2::CENTER_CENTER,
                "Adicione",
                FontId::proportional(12.5),
                p.text,
            );
            painter.text(
                center + Vec2::new(0.0, 10.0 * k),
                Align2::CENTER_CENTER,
                "uma ação",
                FontId::proportional(12.0),
                p.muted,
            );
        } else {
            let crumbs = self.model.crumbs();
            let level_name = crumbs.last().map_or(menu_model::ROOT_NAME, String::as_str);
            // A corda do círculo 10 px acima do centro ainda deixa 5 px de cada lado. Num anel
            // pequeno o nome diminui até 11 px antes de ganhar reticências.
            let max = HUB_RADIUS * 2.0 * k - 10.0;
            let size = [13.0, 12.0, 11.0]
                .into_iter()
                .find(|&size| {
                    painter
                        .layout_no_wrap(
                            shown(level_name).into_owned(),
                            FontId::proportional(size),
                            p.text,
                        )
                        .size()
                        .x
                        <= max
                })
                .unwrap_or(11.0);
            painter.text(
                center - Vec2::new(0.0, 10.0 * k),
                Align2::CENTER_CENTER,
                fit(&painter, level_name, size, max),
                FontId::proportional(size),
                p.text,
            );
            painter.text(
                center + Vec2::new(0.0, 10.0 * k),
                Align2::CENTER_CENTER,
                format!("{} de {MAX_ITEMS_PER_LEVEL}", self.model.used()),
                FontId::proportional(12.0),
                p.muted,
            );
        }

        // Dica abaixo do radial.
        ui.add_space(4.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("Clique para editar · arraste para trocar")
                    .size(12.0)
                    .color(p.muted),
            );
        });

        if let Some((from, to)) = swapped
            && self.model.move_to(from, to)
        {
            self.notice = format!("Item movido para a vaga {}.", to + 1);
            self.notice_is_error = false;
        }
        // Com um app já escolhido, a vaga livre é o segundo clique.
        if reveal_catalog && let Some(app) = self.apps.selected_app() {
            self.apps_add(&app, false);
        } else if reveal_catalog {
            self.model.select(None);
            self.picker_open = false;
            self.focus_catalog_search = true;
            self.notice = "Escolha uma ação no catálogo: ela entra na próxima vaga.".into();
            self.notice_is_error = false;
        }
        if let Some(choice) = clicked {
            self.model.select(choice);
            self.picker_open = false;
        }
        if let Some(index) = opened {
            self.model.open(index);
            self.picker_open = false;
        }
    }

    // --------------------------------------------------------------------------------------
    // Inspetor (~390 px)
    // --------------------------------------------------------------------------------------

    fn inspector(&mut self, ui: &mut egui::Ui, general: &str, global: &str, studio: &StudioConfig) {
        let p = pal();
        let Some(index) = self.model.selected() else {
            inner_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new("Nada escolhido")
                        .size(14.0)
                        .variation("wght", 700.0)
                        .color(p.text),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "Clique numa vaga do menu para mudar o nome, o ícone, a descrição ou o tema. \
                         Vagas livres recebem a próxima ação que você adicionar.",
                    )
                    .size(12.0)
                    .color(p.muted),
                );
            });
            return;
        };
        let Some(item) = self.model.selected_item().cloned() else {
            return;
        };
        let drawer = is_drawer(&item);
        let level_len = self.model.level().len();
        let crumbs = self.model.crumbs();
        let level_name = crumbs.last().map_or(menu_model::ROOT_NAME, String::as_str);

        // Cabeçalho do inspetor: ícone 44 px, nome 16 px truncado, "Vaga N · <nível>" e menu ⋯.
        let mut header_action = None;
        enum HeaderAct {
            Open,
            Up,
            Down,
            Remove,
        }
        let header_w = ui.available_width().max(120.0);
        let (h_rect, _) = ui.allocate_exact_size(Vec2::new(header_w, 48.0), Sense::hover());
        let icon_rect = Rect::from_min_size(h_rect.min + Vec2::new(0.0, 2.0), Vec2::splat(44.0));
        ui.painter().rect_filled(icon_rect, 10.0, p.surface);
        ui.painter().rect_stroke(
            icon_rect,
            10.0,
            Stroke::new(p.border_width, p.border),
            StrokeKind::Inside,
        );
        paint_item_icon(
            &mut self.icons,
            ui.painter(),
            icon_rect.shrink(9.0),
            &item,
            p.text,
        );

        let more_rect = Rect::from_center_size(
            Pos2::new(h_rect.right() - 18.0, h_rect.center().y),
            Vec2::splat(36.0),
        );
        let more = collection_icon_button(
            ui,
            more_rect,
            "inspector-more",
            "Mais ações do item",
            CardIcon::More,
            true,
        );
        egui::Popup::menu(&more)
            .frame(popup_frame().inner_margin(4))
            .show(|ui| {
                ui.set_min_width(150.0);
                if drawer && menu_action(ui, "Abrir gaveta", p.text) {
                    header_action = Some(HeaderAct::Open);
                }
                if index > 0 && menu_action(ui, "Subir na ordem", p.text) {
                    header_action = Some(HeaderAct::Up);
                }
                if index + 1 < level_len && menu_action(ui, "Descer na ordem", p.text) {
                    header_action = Some(HeaderAct::Down);
                }
                if menu_action(ui, "Tirar do menu", p.danger_text) {
                    header_action = Some(HeaderAct::Remove);
                }
            });

        let text_left = icon_rect.right() + 10.0;
        let text_right = (more_rect.left() - 8.0).max(text_left);
        let title_rect = Rect::from_min_max(
            Pos2::new(text_left, h_rect.top() + 3.0),
            Pos2::new(text_right, h_rect.top() + 26.0),
        );
        let title_shown = shown(&item.label);
        if paint_truncated(ui, title_rect, &title_shown, 16.0, p.text, true) {
            ui.interact(
                title_rect,
                ui.make_persistent_id("inspector-title-tip"),
                Sense::hover(),
            )
            .on_hover_text(title_shown.as_ref());
        }
        let subtitle = format!("Vaga {} · {}", index + 1, shown(level_name));
        let sub_rect = Rect::from_min_max(
            Pos2::new(text_left, h_rect.top() + 26.0),
            Pos2::new(text_right, h_rect.bottom() - 2.0),
        );
        paint_truncated(ui, sub_rect, &subtitle, 12.0, p.muted, false);
        ui.interact(
            icon_rect,
            ui.make_persistent_id("inspector-kind-tip"),
            Sense::hover(),
        )
        .on_hover_text(menu_model::kind_label(&item));

        match header_action {
            Some(HeaderAct::Open) => {
                self.model.open(index);
                return;
            }
            Some(HeaderAct::Up) => {
                self.model.move_up(index);
            }
            Some(HeaderAct::Down) => {
                self.model.move_down(index);
            }
            Some(HeaderAct::Remove) => {
                self.remove(index);
                return;
            }
            None => {}
        }

        ui.add_space(10.0);

        // Cartão Aparência: Nome (36 px), Descrição (58 px) e Ícone numa linha (44 px).
        inner_card().inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Nome.
            ui.label(egui::RichText::new("Nome").size(12.0).color(p.muted));
            ui.add_space(3.0);
            let mut name = item.label.clone();
            let name_resp = widgets::field_36(
                ui,
                ("inspector-name", self.model.id_of(index)),
                &mut name,
                "Nome no menu",
                "Nome",
                36.0,
            );
            if name_resp.changed() {
                self.model.rename(index, &name);
            }
            if name_resp.lost_focus() {
                self.model.end_typing();
            }

            ui.add_space(8.0);

            // Descrição (56-64 px).
            ui.label(egui::RichText::new("Descrição").size(12.0).color(p.muted));
            ui.add_space(3.0);
            let mut text = item.description.clone().unwrap_or_default();
            let default_desc = MenuItem {
                description: None,
                ..item.clone()
            }
            .description();
            let desc_resp = widgets::multiline_field(
                ui,
                ("inspector-desc", self.model.id_of(index)),
                &mut text,
                &default_desc,
                "Descrição",
                58.0,
                DESCRIPTION_MAX_CHARS,
            );
            if desc_resp.changed() {
                self.model.set_description(index, &text);
            }
            if desc_resp.lost_focus() {
                self.model.end_typing();
            }

            ui.add_space(8.0);
            section_divider(ui);
            ui.add_space(6.0);

            // Ícone numa linha: miniatura 36 px, nome amigável, botão "Trocar…" de 36 px.
            let friendly = friendly_icon_name(item.icon.as_deref());
            let tip = item.icon.as_deref().map(|id| {
                let words = menu_model::icon_words(id).unwrap_or(friendly.as_str());
                format!("{words} ({id})")
            });
            let row_w = ui.available_width().max(120.0);
            let (icon_row, _) = ui.allocate_exact_size(Vec2::new(row_w, 44.0), Sense::empty());
            let thumb = Rect::from_center_size(
                Pos2::new(icon_row.left() + 18.0, icon_row.center().y),
                Vec2::splat(36.0),
            );
            ui.painter().rect_filled(thumb, 8.0, p.panel);
            ui.painter().rect_stroke(
                thumb,
                8.0,
                Stroke::new(p.border_width, p.border),
                StrokeKind::Inside,
            );
            paint_item_icon(
                &mut self.icons,
                ui.painter(),
                thumb.shrink(7.0),
                &item,
                p.text,
            );

            let btn_label = if self.picker_open {
                "Fechar"
            } else {
                "Trocar…"
            };
            let btn_w = ui
                .painter()
                .layout_no_wrap(
                    btn_label.into(),
                    egui::TextStyle::Body.resolve(ui.style()),
                    p.text,
                )
                .size()
                .x
                + 24.0;
            let btn_rect = Rect::from_center_size(
                Pos2::new(icon_row.right() - btn_w / 2.0, icon_row.center().y),
                Vec2::new(btn_w, 36.0),
            );
            let mut btn_ui = ui.new_child(egui::UiBuilder::new().max_rect(btn_rect));
            if widgets::button_36(&mut btn_ui, btn_label, Button36Kind::Secondary).clicked() {
                self.picker_open = !self.picker_open;
                self.icon_query.clear();
                self.focus_icon_search = self.picker_open;
            }

            let name_rect = Rect::from_min_max(
                Pos2::new(thumb.right() + 10.0, icon_row.top()),
                Pos2::new(
                    (btn_rect.left() - 8.0).max(thumb.right() + 10.0),
                    icon_row.bottom(),
                ),
            );
            paint_truncated(ui, name_rect, &friendly, 13.5, p.text, false);
            if let Some(tip) = &tip {
                let hover_area = thumb.union(name_rect);
                ui.interact(
                    hover_area,
                    ui.make_persistent_id("icon-row-tooltip"),
                    Sense::hover(),
                )
                .on_hover_text(tip);
            }

            if self.picker_open {
                ui.add_space(6.0);
                self.icon_picker(ui, index, item.icon.as_deref());
            }
        });

        ui.add_space(10.0);

        // Também a gaveta: a tecla dela a abre com o menu aberto.
        self.item_key_card(ui, index, item.key.as_deref());
        ui.add_space(10.0);
        // Na aba Controle, o botão do controle vem logo depois da tecla.
        if self.device == Device::Pad {
            self.item_pad_button_card(ui, index, item.pad_button);
            ui.add_space(10.0);
        }

        // Cartão "SUAS FRASES · N" para ações de Frases (logo abaixo de Aparência, visível sem scroll).
        if let Some(action) = &item.action {
            let phrase_target = match action {
                toolbox_core::Action::Snippets => Some(None),
                toolbox_core::Action::Snippet { name } => Some(Some(name.clone())),
                _ => None,
            };
            if let Some(phrase) = phrase_target {
                inner_card().inner_margin(12).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(format!("SUAS FRASES · {}", self.snippets.len()))
                            .size(11.0)
                            .variation("wght", 700.0)
                            .color(p.muted),
                    );
                    ui.add_space(4.0);
                    if self.snippets.is_empty() {
                        ui.label(
                            egui::RichText::new("Nenhuma frase criada ainda.")
                                .size(12.0)
                                .color(p.muted),
                        );
                    } else {
                        for snippet in self.snippets.iter().take(3) {
                            let row_w = ui.available_width().max(80.0);
                            let (r, _) =
                                ui.allocate_exact_size(Vec2::new(row_w, 24.0), Sense::empty());
                            ui.painter().rect_filled(r, 6.0, p.panel);
                            let line = format!(
                                "{} · {}",
                                shown(&snippet.name),
                                shown(&snippet.text.replace('\n', " "))
                            );
                            let text_r = Rect::from_min_max(
                                r.min + Vec2::new(8.0, 0.0),
                                r.max - Vec2::new(8.0, 0.0),
                            );
                            paint_truncated(ui, text_r, &line, 12.0, p.text, false);
                            ui.add_space(3.0);
                        }
                        if self.snippets.len() > 3 {
                            ui.label(
                                egui::RichText::new(format!(
                                    "… e mais {}",
                                    self.snippets.len() - 3
                                ))
                                .size(11.5)
                                .color(p.muted),
                            );
                        }
                    }
                    ui.add_space(6.0);
                    if widgets::button_36_full(ui, "Editar frases…", Button36Kind::Primary)
                        .clicked()
                    {
                        self.edit_phrases = Some(phrase);
                    }
                });
                ui.add_space(10.0);
            }

            // Cartão Ação: resumo em muted + "Ajustes da ação" recolhível de 36 px.
            inner_card().inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new("O que faz")
                        .size(11.0)
                        .variation("wght", 700.0)
                        .color(p.muted),
                );
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(shown(&default_description(action)))
                        .size(12.5)
                        .color(p.muted),
                );
                ui.add_space(6.0);
                self.action_settings(ui, index, studio);
            });
            ui.add_space(10.0);
        }

        // Tema desta pílula / gaveta / histórico: linha de 36 px com seletor ancorado.
        let history = matches!(item.action, Some(toolbox_core::Action::ClipboardHistory));
        let inherited = if history {
            global
        } else {
            self.model.inherited_theme(general)
        }
        .to_owned();
        let origin_hint = if history {
            "Do tema geral"
        } else {
            "Herdado deste nível"
        };
        let mut choice = if history {
            (!self.model.clipboard_theme.is_empty()).then(|| self.model.clipboard_theme.clone())
        } else {
            item.theme.clone()
        };
        let before = choice.clone();
        let effective_name = choice.as_deref().unwrap_or(&inherited);
        let effective_title = self.theme_title(effective_name).to_owned();
        let value_text = if choice.is_some() {
            effective_title.clone()
        } else {
            format!("{effective_title} (herdado)")
        };
        let dot_color = self.theme_accent(effective_name).unwrap_or(p.accent);

        inner_card().inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let kind_title = menu_model::inspector_theme_kind(&item);
            if drawer {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(kind_title).size(12.0).color(p.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(shown(&value_text))
                                .size(12.0)
                                .color(p.text),
                        );
                    });
                });
                ui.add_space(6.0);
                let cards: Vec<(Option<String>, String, Color32)> = self
                    .theme_cards(&inherited)
                    .into_iter()
                    .map(|(n, t, c)| (n.map(str::to_owned), t, c))
                    .collect();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                    for (name, title, accent) in cards {
                        let on = choice == name;
                        if widgets_menu::theme_dot_swatch(ui, accent, name.is_none(), on, &title)
                            .clicked()
                        {
                            choice = name;
                        }
                    }
                });
            } else {
                let accessible = format!("{kind_title}: {value_text}");
                let trigger = theme_row_button(ui, kind_title, &value_text, dot_color, &accessible);
                egui::Popup::menu(&trigger).frame(popup_frame()).show(|ui| {
                    self.theme_picker_popup(ui, &mut choice, &inherited, origin_hint);
                });
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(menu_model::inspector_theme_hint(&item))
                    .size(12.0)
                    .color(p.muted),
            );
            ui.add_space(8.0);
            section_divider(ui);
            ui.add_space(8.0);

            // Destaque deste item em linha de 52 px com "Do tema" explícito e foco nas amostras.
            let current_hl = item.highlight.and_then(|h| h.color);
            let hl_name = HIGHLIGHTS
                .iter()
                .find(|(hex, _)| hex.and_then(|h| Rgba::parse(h).ok()) == current_hl)
                .map_or(
                    "Do tema",
                    |(hex, label)| {
                        if hex.is_none() { "Do tema" } else { *label }
                    },
                );
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Destaque").size(12.0).color(p.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(hl_name).size(12.0).color(p.text));
                });
            });
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), 36.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (hex, label) in HIGHLIGHTS {
                        let value = hex.and_then(|h| Rgba::parse(h).ok());
                        let (rect, response) =
                            ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                        let on = value == current_hl;
                        let tip_label = if value.is_none() { "Do tema" } else { label };
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(Role::Button, true, on, tip_label)
                        });
                        let painter = ui.painter();
                        painter.circle_filled(rect.center(), 10.5, value.map_or(p.panel, color));
                        if response.hovered() {
                            painter.circle_filled(
                                rect.center(),
                                10.5,
                                window_style::hover_overlay(&p),
                            );
                        }
                        let ring_stroke = if response.has_focus() {
                            window_style::focus_stroke(&p)
                        } else if on {
                            Stroke::new(2.0, p.accent_ink)
                        } else {
                            Stroke::new(1.5, p.border)
                        };
                        painter.circle_stroke(rect.center(), 12.5, ring_stroke);
                        if value.is_none() {
                            painter.text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                "T",
                                FontId::proportional(11.0),
                                p.muted,
                            );
                        }
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(tip_label)
                            .clicked()
                        {
                            self.model.set_highlight_color(index, value);
                            self.model.end_typing();
                        }
                    }
                },
            );
        });

        if choice != before {
            if drawer {
                self.model.set_theme(index, choice.as_deref());
            } else {
                let mut path = self.model.path().to_vec();
                path.push(index);
                self.model.set_item_theme(&path, choice);
            }
            self.model.end_typing();
        }

        if drawer {
            ui.add_space(12.0);
            if widgets::button_36_full(ui, "Abrir gaveta", Button36Kind::Secondary)
                .on_hover_text(count_label(item.items.len()))
                .clicked()
            {
                self.model.open(index);
                self.picker_open = false;
                return;
            }
        }

        if self.device == Device::Mouse {
            ui.add_space(12.0);
            self.item_pad_button_card(ui, index, item.pad_button);
        }

        ui.add_space(12.0);
        section_divider(ui);
        ui.add_space(10.0);

        if widgets::button_36_full(ui, "Tirar do menu", Button36Kind::DangerOutline).clicked() {
            self.remove(index);
        }
    }

    /// "Tecla no menu": tecla ou combinação gravada na própria janela.
    fn item_key_card(&mut self, ui: &mut egui::Ui, index: usize, current: Option<&str>) {
        let p = pal();
        let Some(id) = self.model.id_of(index) else {
            return;
        };
        let target = Recording::Item(id);
        let recording = self.recording == Some(target);
        let drawer = self.model.level().get(index).is_some_and(is_drawer);
        inner_card().inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Tecla no menu")
                    .size(12.0)
                    .color(p.muted),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let max_cap = (ui.available_width() - 8.0).max(40.0);
                let cap_w = match current {
                    Some(key) => widgets_menu::keycap_size(ui.painter(), key, Some(max_cap))
                        .x
                        .max(40.0),
                    None => 40.0,
                };
                let (cap, _) = ui.allocate_exact_size(Vec2::new(cap_w, 36.0), Sense::hover());
                match current {
                    Some(key) => {
                        widgets_menu::keycap(
                            ui.painter(),
                            cap.min + Vec2::new(0.0, 10.0),
                            key,
                            Some(max_cap),
                        );
                    }
                    None => {
                        ui.painter().text(
                            cap.left_center(),
                            Align2::LEFT_CENTER,
                            "—",
                            FontId::proportional(14.0),
                            p.muted,
                        );
                    }
                }
                let label = if recording {
                    "Cancelar gravação"
                } else {
                    "Gravar tecla"
                };
                if widgets::button_36(ui, label, Button36Kind::Secondary).clicked() {
                    if recording {
                        self.cancel_recording();
                    } else {
                        self.start_recording(target);
                    }
                }
                if current.is_some()
                    && widgets::button_36(ui, "Tirar tecla", Button36Kind::Secondary).clicked()
                {
                    self.cancel_recording();
                    self.model.set_key(index, None);
                    self.model.end_typing();
                }
            });
            ui.add_space(4.0);
            let help = match (recording, self.record_hint) {
                (true, true) => {
                    "Use a–z, 0–9, F1–F12, setas, Espaço ou Enter, com ou sem Ctrl, Alt, Shift ou Meta (exceto Tab e Esc)."
                }
                (true, false) => "Aperte a tecla ou combinação nesta janela. Esc cancela.",
                _ if drawer => "Com o menu aberto, aperte esta tecla ou combinação para abrir a gaveta.",
                _ => "Com o menu aberto, aperte esta tecla ou combinação para escolher o item.",
            };
            ui.label(egui::RichText::new(help).size(12.0).color(p.muted));
        });
    }

    /// "Botão do controle": o botão do controle que escolhe o item com o menu aberto pelo
    /// controle, gravado apertando-o (só para leitura, sem grab, e só enquanto espera).
    fn item_pad_button_card(&mut self, ui: &mut egui::Ui, index: usize, current: Option<u16>) {
        let p = pal();
        let Some(item_id) = self.model.id_of(index) else {
            return;
        };
        let shared = item_pad_state(ui.ctx());
        let mut state = shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        // Um resultado que chegou depois de trocar de item não vale para o item novo.
        if let PadRecording::Got(id, code) = &state {
            let (id, code) = (*id, *code);
            let applied = id == item_id;
            let mut next = PadRecording::Idle;
            if applied && !self.model.set_pad_button(index, Some(code)) {
                next = PadRecording::Failed(match self.model.pad_button_holder(index, code) {
                    Some(label) => format!(
                        "Esse botão já é do item “{label}” deste menu. Cada botão vale para o menu inteiro."
                    ),
                    None if self.model.pad_switcher == Some(code) => {
                        "Esse botão abre o Alt+Tab do controle. Escolha outro.".into()
                    }
                    None if self.model.pad_toggle() == Some(code) => {
                        "Esse botão liga e desliga o modo mouse. Escolha outro.".into()
                    }
                    None => "Esse botão é reservado e não pode ser atalho.".into(),
                });
            }
            if applied {
                self.model.end_typing();
            }
            *shared.lock().unwrap_or_else(PoisonError::into_inner) = next.clone();
            state = next;
        }
        let waiting = matches!(state, PadRecording::Waiting(id) if id == item_id);
        inner_card().inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Botão do controle")
                    .size(12.0)
                    .color(p.muted),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(match current {
                        Some(code) => crate::pad_section::button_name(code),
                        None => "—".to_owned(),
                    })
                    .size(14.0)
                    .color(if current.is_some() { p.text } else { p.muted }),
                );
                let label = if waiting {
                    "Gravando…"
                } else {
                    "Gravar botão"
                };
                if widgets::button_36(ui, label, Button36Kind::Secondary).clicked() && !waiting {
                    self.start_item_pad_recording(ui.ctx(), item_id);
                }
                if current.is_some()
                    && widgets::button_36(ui, "Tirar botão", Button36Kind::Secondary).clicked()
                {
                    self.model.set_pad_button(index, None);
                    self.model.end_typing();
                }
            });
            ui.add_space(4.0);
            let help = match &state {
                PadRecording::Waiting(id) if *id == item_id => {
                    "Aperte agora o botão no controle…".to_owned()
                }
                PadRecording::Failed(why) => why.clone(),
                _ => "Com o menu aberto pelo controle, este botão escolhe o item (X, Y, LB, RB, \
                      LT, RT, L3, R3 ou Start; A, B e Guide ficam de fora)."
                    .to_owned(),
            };
            ui.label(egui::RichText::new(help).size(12.0).color(p.muted));
        });
    }

    /// Começa a gravar o botão do controle do item `item_id` (cancela qualquer outra gravação
    /// do controle que esperava na janela).
    fn start_item_pad_recording(&self, ctx: &egui::Context, item_id: menu_model::ItemId) {
        let shared = item_pad_state(ctx);
        {
            let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
            if *state == PadRecording::Waiting(item_id) {
                return;
            }
            *state = PadRecording::Waiting(item_id);
        }
        let cancelled = shared.clone();
        crate::pad_capture::start(
            ctx,
            crate::pad_capture::CaptureKind::Shortcut {
                trigger: self.model.pad_trigger,
            },
            move || {
                let mut state = cancelled.lock().unwrap_or_else(PoisonError::into_inner);
                // Só a espera deste item: a gravação nova pode ser de outro item.
                if *state == PadRecording::Waiting(item_id) {
                    *state = PadRecording::Idle;
                }
            },
            move |result| {
                *shared.lock().unwrap_or_else(PoisonError::into_inner) =
                    match crate::pad_capture::outcome(result) {
                        Ok(code) => PadRecording::Got(item_id, code),
                        Err(why) => PadRecording::Failed(why),
                    };
            },
        );
    }

    fn icon_picker(&mut self, ui: &mut egui::Ui, index: usize, current: Option<&str>) {
        let p = pal();
        egui::Frame::new()
            .fill(p.panel)
            .stroke(Stroke::new(p.border_width, p.border))
            .corner_radius(12)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let search = widgets::field_36(
                    ui,
                    "icon-picker-search",
                    &mut self.icon_query,
                    "Buscar ícone: lixeira, microfone…",
                    "Buscar ícone",
                    36.0,
                );
                if std::mem::take(&mut self.focus_icon_search) {
                    search.request_focus();
                }

                ui.add_space(6.0);
                // Opção fixa "Sem ícone" separada no topo.
                let mut picked: Option<Option<&str>> = None;
                let none_selected = current.is_none();
                let (none_rect, none_resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
                ui.painter().rect_filled(
                    none_rect,
                    8.0,
                    if none_selected {
                        p.surface_2
                    } else {
                        p.surface
                    },
                );
                if none_resp.hovered() {
                    ui.painter()
                        .rect_filled(none_rect, 8.0, window_style::hover_overlay(&p));
                }
                let none_stroke = if none_resp.has_focus() {
                    window_style::focus_stroke(&p)
                } else if none_selected {
                    Stroke::new(2.0, p.accent_ink)
                } else {
                    Stroke::new(1.0, p.border)
                };
                ui.painter()
                    .rect_stroke(none_rect, 8.0, none_stroke, StrokeKind::Inside);
                let box_r = Rect::from_center_size(
                    Pos2::new(none_rect.left() + 18.0, none_rect.center().y),
                    Vec2::splat(18.0),
                );
                dashed_rect(ui.painter(), box_r, p.muted);
                ui.painter().text(
                    Pos2::new(box_r.right() + 10.0, none_rect.center().y),
                    Align2::LEFT_CENTER,
                    "Sem ícone",
                    FontId::proportional(13.0),
                    if none_selected { p.text } else { p.muted },
                );
                let none_resp = none_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                none_resp.widget_info(|| {
                    egui::WidgetInfo::selected(Role::Button, true, none_selected, "Sem ícone")
                });
                if none_resp.clicked() {
                    picked = Some(None);
                }

                ui.add_space(6.0);
                let results = menu_model::search_icons(&self.icon_query);
                if results.is_empty() {
                    ui.label(
                        egui::RichText::new("Nenhum ícone encontrado.")
                            .size(12.0)
                            .color(p.muted),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("icon-picker-grid")
                        .max_height(240.0)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                                for (icon, words) in results {
                                    let short = words.split(',').next().unwrap_or(icon).trim();
                                    let on = current == Some(icon);
                                    if icon_tile(&mut self.icons, ui, Some(icon), short, on)
                                        .on_hover_text(format!("{words} ({icon})"))
                                        .clicked()
                                    {
                                        picked = Some(Some(icon));
                                    }
                                }
                            });
                        });
                }

                if let Some(icon) = picked {
                    self.model.set_icon(index, icon);
                    self.model.end_typing();
                }
            });
    }

    fn remove(&mut self, index: usize) {
        if let Removal::Removed = self.model.request_removal(index) {
            self.notice = "Item tirado do menu. Dá para desfazer até salvar.".into();
            self.notice_is_error = false;
        }
    }

    /// Ajustes da ação (programa, endereço, atalho, operação…), com cabeçalho recolhível de 36 px.
    fn action_settings(&mut self, ui: &mut egui::Ui, index: usize, studio: &StudioConfig) {
        let p = pal();
        let Some(mut fields) = self.model.action_fields(index) else {
            return;
        };
        let is_studio = fields.get("type").and_then(toml::Value::as_str) == Some("studio");
        let problem = self.model.draft_problem(index);
        let state_id = ui.make_persistent_id(("action-settings-open", self.model.id_of(index)));
        let default_open = problem.is_some() || is_studio;
        let mut open = ui
            .data_mut(|d| d.get_temp::<bool>(state_id))
            .unwrap_or(default_open);
        if problem.is_some() {
            open = true;
        }
        widgets::collapsible_header_36(ui, state_id, "Ajustes da ação", &mut open);
        ui.data_mut(|d| d.insert_temp(state_id, open));

        if open {
            ui.add_space(6.0);
            if is_studio {
                self.studio_settings(ui, index, &fields, studio);
                return;
            }
            let before = fields.clone();
            crate::action_form(ui, &mut fields);
            if fields != before {
                self.model.edit_action_fields(index, fields);
            }
        }
        if let Some(problem) = problem {
            ui.add_space(6.0);
            warning_banner().show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Ajustes incompletos ({}): a ação anterior continua valendo e o menu \
                         não pode ser salvo até corrigir.",
                        shown(&problem)
                    ))
                    .size(12.0)
                    .color(p.danger_text),
                );
            });
        }
    }

    /// Pílula do Estúdio: trilho curto para o modo, seletor de 36 px para conjuntos/receitas e
    /// busca + linhas de 52 px para ferramenta inicial.
    fn studio_settings(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        fields: &toml::Value,
        studio: &StudioConfig,
    ) {
        let p = pal();
        let id = self.model.id_of(index);
        let mut pill = StudioPill::from_fields(fields);
        let before = pill.clone();
        let unavailable_id = ui.make_persistent_id(("studio-unavailable", id));
        let mut unavailable: Option<OpenKind> = ui.data_mut(|d| d.get_temp(unavailable_id));

        ui.label(egui::RichText::new("Abrir").size(12.0).color(p.muted));
        ui.add_space(4.0);
        let mut kind = pill.kind();
        let kinds: Vec<(OpenKind, &str)> = OpenKind::ALL.iter().map(|k| (*k, k.label())).collect();
        if widgets::segmented_wrapped(ui, ("studio-open", id), &mut kind, &kinds).changed() {
            if pill.set_kind(kind, studio) {
                unavailable = None;
            } else {
                unavailable = Some(kind);
            }
            ui.data_mut(|d| d.insert_temp(unavailable_id, unavailable));
        }

        if let Some(missing) = unavailable {
            ui.add_space(4.0);
            let msg = match missing {
                OpenKind::Set => "Nenhum conjunto criado: crie um conjunto na página Estúdio.",
                _ => "Nenhuma receita criada: crie uma receita na página Estúdio.",
            };
            ui.label(egui::RichText::new(msg).size(12.0).color(p.muted));
        }

        ui.add_space(6.0);
        let names: Vec<&str> = match &pill.open {
            StudioOpen::Set { .. } => studio.sets.iter().map(|s| s.name.as_str()).collect(),
            StudioOpen::Recipe { .. } => studio.recipes.iter().map(|r| r.name.as_str()).collect(),
            StudioOpen::Last | StudioOpen::Category { .. } => Vec::new(),
        };
        let is_set = matches!(&pill.open, StudioOpen::Set { .. });
        match &mut pill.open {
            StudioOpen::Last => {
                ui.label(
                    egui::RichText::new("Abre na última categoria, conjunto ou receita usada.")
                        .size(12.0)
                        .color(p.muted),
                );
            }
            StudioOpen::Category { category } => {
                let categories: Vec<(StudioCategory, &str)> = StudioCategory::LEVA1
                    .iter()
                    .map(|c| (*c, c.label()))
                    .collect();
                widgets::segmented(ui, ("studio-category", id), category, &categories);
            }
            StudioOpen::Set { name } | StudioOpen::Recipe { name } => {
                let chosen_exists = names.contains(&name.as_str());
                if !chosen_exists {
                    warning_banner().show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "\"{}\" não existe no Estúdio; a janela abre na última categoria.",
                                shown(name)
                            ))
                            .size(12.0)
                            .color(p.danger_text),
                        );
                    });
                    ui.add_space(4.0);
                }
                if names.is_empty() {
                    let msg = if is_set {
                        "Crie um conjunto na página Estúdio."
                    } else {
                        "Crie uma receita na página Estúdio."
                    };
                    ui.label(egui::RichText::new(msg).size(12.0).color(p.muted));
                } else {
                    let label_prefix = if is_set { "Conjunto" } else { "Receita" };
                    let trigger = dropdown_36(ui, &shown(name), &format!("{label_prefix}: {name}"));
                    egui::Popup::menu(&trigger).frame(popup_frame()).show(|ui| {
                        ui.set_min_width(220.0);
                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .show(ui, |ui| {
                                for candidate in &names {
                                    let active = *candidate == name.as_str();
                                    if selectable_row_52(
                                        ui,
                                        &shown(candidate),
                                        label_prefix,
                                        active,
                                    )
                                    .clicked()
                                    {
                                        *name = (*candidate).to_owned();
                                        ui.close();
                                    }
                                }
                            });
                    });
                }
            }
        }

        ui.add_space(10.0);
        ui.label(
            egui::RichText::new("Ferramenta inicial")
                .size(12.0)
                .color(p.muted),
        );
        ui.add_space(4.0);
        let current = match &pill.tool {
            Some(tool) => {
                let r = toolbox_core::studio::ToolRef(tool.clone());
                match r.resolve() {
                    Some(spec) => spec.name.to_owned(),
                    None => format!("{tool} (não existe)"),
                }
            }
            None => "Nenhuma: a última usada".to_owned(),
        };
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(shown(&current))
                    .size(13.0)
                    .color(p.text),
            );
            if pill.tool.is_some()
                && widgets::button_36(ui, "Tirar", Button36Kind::Secondary).clicked()
            {
                pill.tool = None;
            }
        });
        ui.add_space(4.0);
        widgets::field_36(
            ui,
            ("studio-tool-search", id),
            &mut self.studio_tool_query,
            "Buscar ferramenta",
            "Buscar ferramenta",
            36.0,
        );
        if !self.studio_tool_query.trim().is_empty() {
            ui.add_space(4.0);
            let specs: Vec<_> = toolbox_core::studio::search(&self.studio_tool_query)
                .into_iter()
                .take(8)
                .collect();
            if specs.is_empty() {
                ui.label(
                    egui::RichText::new("Nenhuma ferramenta encontrada.")
                        .size(12.0)
                        .color(p.muted),
                );
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(("studio-tool-results", id))
                    .max_height(210.0)
                    .show(ui, |ui| {
                        for spec in specs {
                            let selected = pill.tool.as_deref() == Some(spec.id);
                            if selectable_row_52(ui, spec.name, spec.description, selected)
                                .clicked()
                            {
                                pill.tool = Some(spec.id.to_owned());
                            }
                        }
                    });
            }
        }
        if pill != before {
            if pill.tool != before.tool {
                self.studio_tool_query.clear();
            }
            self.model.edit_action_fields(index, pill.fields());
            self.model.end_typing();
        }
    }

    // --------------------------------------------------------------------------------------
    // Prévia · Lista (linhas de 52 px em cartão de raio 12)
    // --------------------------------------------------------------------------------------

    fn list(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        ui.label(
            egui::RichText::new("Arraste uma linha para mudar a ordem, ou use as setas.")
                .size(12.0)
                .color(p.muted),
        );
        ui.add_space(8.0);
        let level: Vec<MenuItem> = self.model.level().to_vec();
        let selected = self.model.selected();

        if level.is_empty() {
            inner_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new("Nenhuma ação neste nível")
                            .size(14.0)
                            .variation("wght", 700.0)
                            .color(p.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Adicione uma ação do catálogo ou crie uma gaveta para organizar.",
                        )
                        .size(12.0)
                        .color(p.muted),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if widgets::button_36(ui, "Adicionar ação", Button36Kind::Primary).clicked()
                        {
                            self.focus_catalog_search = true;
                        }
                        if widgets::button_36(ui, "Nova gaveta", Button36Kind::Secondary).clicked()
                        {
                            let _ = self.model.add_drawer();
                        }
                    });
                    ui.add_space(12.0);
                });
            });
            return;
        }

        let mut dropped: Option<(usize, usize)> = None;
        let mut moved: Option<(usize, usize)> = None;
        enum Act {
            Open(usize),
            Edit(usize),
        }
        let mut act = None;

        inner_card().inner_margin(4).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, item) in level.iter().enumerate() {
                if index > 0 {
                    section_divider(ui);
                }
                let is_selected = selected == Some(index);
                let has_err = self.model.has_draft(index);
                let drag_id = ui.make_persistent_id(("menu-list-row", self.model.id_of(index)));
                let row = widgets::drag_source(ui, drag_id, index, |ui| {
                    let row_w = ui.available_width().max(140.0);
                    let (rect, row_resp) =
                        ui.allocate_exact_size(Vec2::new(row_w, 52.0), Sense::click());
                    let hovered = ui.rect_contains_pointer(rect);
                    if is_selected {
                        ui.painter()
                            .rect_filled(rect, 8.0, window_style::selected_overlay(&p));
                    }
                    if hovered {
                        ui.painter()
                            .rect_filled(rect, 8.0, window_style::hover_overlay(&p));
                    }
                    if is_selected {
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                Pos2::new(rect.left() + 2.0, rect.top() + 8.0),
                                Vec2::new(3.0, rect.height() - 16.0),
                            ),
                            2.0,
                            p.accent,
                        );
                    }
                    if has_err {
                        ui.painter().rect_stroke(
                            rect.shrink(1.0),
                            8.0,
                            Stroke::new(1.5, p.danger),
                            StrokeKind::Inside,
                        );
                    }

                    // Alça de arrasto (6 pontos) à esquerda.
                    let y = rect.center().y;
                    paint_drag_handle(ui, Pos2::new(rect.left() + 16.0, y), p.muted);

                    // Ícone 32 px.
                    let icon_rect =
                        Rect::from_center_size(Pos2::new(rect.left() + 46.0, y), Vec2::splat(32.0));
                    ui.painter().rect_filled(icon_rect, 8.0, p.panel);
                    ui.painter().rect_stroke(
                        icon_rect,
                        8.0,
                        Stroke::new(1.0, p.border),
                        StrokeKind::Inside,
                    );
                    paint_item_icon(
                        &mut self.icons,
                        ui.painter(),
                        icon_rect.shrink(6.0),
                        item,
                        if is_selected { p.accent } else { p.text },
                    );

                    // Botão Editar / Abrir » à direita.
                    let drawer = is_drawer(item);
                    let edit_label = if drawer { "Abrir »" } else { "Editar" };
                    let btn_w = ui
                        .painter()
                        .layout_no_wrap(
                            edit_label.into(),
                            egui::TextStyle::Body.resolve(ui.style()),
                            p.text,
                        )
                        .size()
                        .x
                        + 24.0;
                    let btn_rect = Rect::from_center_size(
                        Pos2::new(rect.right() - 8.0 - btn_w / 2.0, y),
                        Vec2::new(btn_w, 36.0),
                    );
                    let mut btn_ui = ui.new_child(egui::UiBuilder::new().max_rect(btn_rect));
                    let btn_resp =
                        widgets::button_36(&mut btn_ui, edit_label, Button36Kind::Secondary);
                    if btn_resp.clicked() {
                        act = Some(if drawer {
                            Act::Open(index)
                        } else {
                            Act::Edit(index)
                        });
                    }

                    // Setas Subir/Descer em posição fixa (visíveis no hover ou foco).
                    let arrows_rect = Rect::from_center_size(
                        Pos2::new(btn_rect.left() - 24.0, y),
                        Vec2::new(32.0, 28.0),
                    );
                    if let Some(step) = move_buttons(
                        ui,
                        arrows_rect,
                        (index, level.len()),
                        &item.label,
                        hovered || btn_resp.has_focus() || is_selected,
                    ) {
                        moved = Some(step);
                    }

                    // Título e subtítulo truncáveis.
                    let text_left = icon_rect.right() + 10.0;
                    let text_right = (arrows_rect.left() - 8.0).max(text_left);
                    let title_r = Rect::from_min_max(
                        Pos2::new(text_left, rect.top() + 7.0),
                        Pos2::new(text_right, y + 1.0),
                    );
                    let sub_r = Rect::from_min_max(
                        Pos2::new(text_left, y + 2.0),
                        Pos2::new(text_right, rect.bottom() - 6.0),
                    );
                    let title_s = shown(&item.label);
                    let desc_raw = item.description();
                    let desc_s = if has_err {
                        Cow::Borrowed("Ajustes incompletos: corrija para salvar.")
                    } else {
                        shown(&desc_raw)
                    };
                    paint_truncated(ui, title_r, &title_s, 13.5, p.text, true);
                    let elided = paint_truncated(
                        ui,
                        sub_r,
                        &desc_s,
                        12.0,
                        if has_err { p.danger_text } else { p.muted },
                        false,
                    );
                    if elided {
                        ui.interact(
                            sub_r,
                            ui.make_persistent_id(("list-tip", index)),
                            Sense::hover(),
                        )
                        .on_hover_text(desc_s.as_ref());
                    }
                    if row_resp.clicked() && act.is_none() {
                        act = Some(Act::Edit(index));
                    }
                });

                let response = row.response;
                if response.dnd_hover_payload::<usize>().is_some()
                    && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
                {
                    let before = pointer.y < response.rect.center().y;
                    let y = if before {
                        response.rect.top() - 1.0
                    } else {
                        response.rect.bottom() + 1.0
                    };
                    ui.painter()
                        .hline(response.rect.x_range(), y, Stroke::new(2.0, p.accent_ink));
                    if let Some(from) = response.dnd_release_payload::<usize>() {
                        dropped = Some((*from, if before { index } else { index + 1 }));
                    }
                }
            }
        });

        ui.add_space(10.0);
        ui.add_enabled_ui(!self.model.is_full(), |ui| {
            if widgets::button_36_full(ui, "+ Nova gaveta", Button36Kind::Secondary)
                .on_disabled_hover_text("Este nível já tem 8 itens.")
                .clicked()
            {
                let _ = self.model.add_drawer();
            }
        });

        if let Some((from, slot)) = dropped {
            let to = if slot > from { slot - 1 } else { slot };
            if self.model.move_to(from, to) {
                self.notice = format!("Item movido para a vaga {}.", to + 1);
                self.notice_is_error = false;
            }
        } else if let Some((from, to)) = moved
            && self.model.move_to(from, to)
        {
            self.notice = format!("Item movido para a vaga {}.", to + 1);
            self.notice_is_error = false;
        }
        match act {
            Some(Act::Open(i)) => {
                self.model.open(i);
                self.picker_open = false;
            }
            Some(Act::Edit(i)) => {
                self.model.select(Some(i));
                self.picker_open = false;
            }
            None => {}
        }
    }

    // --------------------------------------------------------------------------------------
    // Rodapé estável (altura fixa de 40 px internos) e diálogo de confirmação (raio 12)
    // --------------------------------------------------------------------------------------

    fn footer(&mut self, ui: &mut egui::Ui, pending: usize) {
        let p = pal();
        let problems = self.model.problems();
        // Divisor de 1 px no topo da faixa do rodapé.
        let top_y = ui.max_rect().top();
        ui.painter()
            .hline(ui.max_rect().x_range(), top_y, Stroke::new(1.0, p.border));

        let width = ui.available_width().max(120.0);
        ui.allocate_ui_with_layout(
            Vec2::new(width, 40.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                // Atalho Ctrl+Z para desfazer quando nenhum campo de texto está focado.
                // `egui_wants_keyboard_input` valeria para qualquer foco, até o do slider.
                let text_focused = ui.ctx().text_edit_focused();
                let undo_key = !text_focused
                    && self.model.pending_removal().is_none()
                    && self.model.can_undo()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z));
                if undo_key {
                    self.model.undo();
                }

                // Direita: controles de 36 px em posições estáveis (desabilitados a 40%).
                let mut do_undo = false;
                let mut do_redo = false;
                let right_reserved = 230.0;
                let left_w = (width - right_reserved).max(80.0);

                // Esquerda: erro em danger_text (truncado com tooltip) ou contagem com bolinha amarela.
                let (status_rect, _) =
                    ui.allocate_exact_size(Vec2::new(left_w, 36.0), Sense::hover());
                if let Some(problem) = problems.first() {
                    let more = match problems.len() {
                        1 => String::new(),
                        n => format!(" (e mais {})", n - 1),
                    };
                    let full_msg = format!("Falta corrigir: {}{more}", shown(problem));
                    ui.painter().circle_filled(
                        Pos2::new(status_rect.left() + 5.0, status_rect.center().y),
                        4.0,
                        p.danger,
                    );
                    let text_r = Rect::from_min_max(
                        Pos2::new(status_rect.left() + 16.0, status_rect.top()),
                        status_rect.right_bottom(),
                    );
                    paint_truncated(ui, text_r, &full_msg, 12.5, p.danger_text, false);
                    ui.interact(
                        status_rect,
                        ui.make_persistent_id("menu-footer-err-tip"),
                        Sense::hover(),
                    )
                    .on_hover_text(full_msg);
                } else if pending > 0 {
                    let label = if pending == 1 {
                        "1 mudança não salva".to_owned()
                    } else {
                        format!("{pending} mudanças não salvas")
                    };
                    ui.painter().circle_filled(
                        Pos2::new(status_rect.left() + 5.0, status_rect.center().y),
                        4.0,
                        warning_dot_color(p),
                    );
                    let text_r = Rect::from_min_max(
                        Pos2::new(status_rect.left() + 16.0, status_rect.top()),
                        status_rect.right_bottom(),
                    );
                    paint_truncated(ui, text_r, &label, 12.5, p.text, false);
                    ui.interact(
                        status_rect,
                        ui.make_persistent_id("menu-footer-pending-tip"),
                        Sense::hover(),
                    )
                    .on_hover_text(menu_model::changes_text(pending));
                } else {
                    paint_truncated(
                        ui,
                        status_rect,
                        "Nenhuma mudança não salva",
                        12.5,
                        p.muted,
                        false,
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(self.model.can_redo(), |ui| {
                        if widgets::button_36(ui, "Refazer", Button36Kind::Secondary).clicked() {
                            do_redo = true;
                        }
                    });
                    ui.add_enabled_ui(self.model.can_undo(), |ui| {
                        if widgets::button_36(ui, "Desfazer", Button36Kind::Ghost)
                            .on_hover_text("Desfazer última alteração (Ctrl Z)")
                            .clicked()
                        {
                            do_undo = true;
                        }
                    });
                });

                if do_undo {
                    self.model.undo();
                } else if do_redo {
                    self.model.redo();
                }
            },
        );
    }

    fn confirm_dialog(&mut self, ui: &mut egui::Ui) {
        let Some((name, count)) = self.model.pending_removal() else {
            self.confirm_was_open = false;
            return;
        };
        let p = pal();
        let just_opened = !self.confirm_was_open;
        self.confirm_was_open = true;
        let max_w = (ui.ctx().content_rect().width() - 32.0).clamp(260.0, 396.0);
        let mut decision = None;
        let modal = egui::Modal::new(egui::Id::unique("menu-remove-drawer"))
            .frame(window_style::card_frame(&p).inner_margin(18))
            .show(ui.ctx(), |ui| {
                ui.set_width(max_w);
                ui.label(
                    egui::RichText::new(format!("Tirar a gaveta \"{}\"?", shown(&name)))
                        .size(16.0)
                        .variation("wght", 700.0)
                        .color(p.text),
                );
                ui.add_space(10.0);
                warning_banner().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let impact = if count == 1 {
                        "1 item dentro desta gaveta sai junto.".to_owned()
                    } else {
                        format!("{count} itens dentro desta gaveta saem junto.")
                    };
                    ui.label(
                        egui::RichText::new(impact)
                            .size(13.0)
                            .variation("wght", 600.0)
                            .color(p.danger_text),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new("Dá para desfazer até você salvar.")
                            .size(12.0)
                            .color(p.muted),
                    );
                });
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button_36(ui, "Tirar gaveta", Button36Kind::Danger).clicked() {
                        decision = Some(true);
                    }
                    let cancel = widgets::button_36(ui, "Cancelar", Button36Kind::Secondary);
                    if just_opened {
                        cancel.request_focus();
                    }
                    if cancel.clicked() {
                        decision = Some(false);
                    }
                });
            });
        if modal.should_close() && decision.is_none() {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                self.model.confirm_removal();
                self.confirm_was_open = false;
                self.notice = "Gaveta tirada do menu. Dá para desfazer até salvar.".into();
                self.notice_is_error = false;
            }
            Some(false) => {
                self.model.cancel_removal();
                self.confirm_was_open = false;
            }
            None => {}
        }
    }
}

// ------------------------------------------------------------------------------------------
// Peças de desenho (todas na paleta do tema ativo)
// ------------------------------------------------------------------------------------------

/// Linha de "Botões do controle": selo colorido com o botão, nome, o que faz e "Trocar".
/// Devolve `true` quando "Trocar" é clicado (e nenhuma gravação desse botão espera).
/// Chamadas do desenho do controle: os botões definidos e os botões dos itens do menu
/// principal (de qualquer gaveta).
fn pad_callouts(
    rows: &[crate::pad_section::BindingRow],
    menu: &Menu,
) -> Vec<widgets_menu::PadCallout> {
    use crate::pad_section::{Binding, button_tag};
    fn items(list: &[MenuItem], out: &mut Vec<widgets_menu::PadCallout>) {
        for item in list {
            if let Some(code) = item.pad_button {
                out.push(widgets_menu::PadCallout {
                    code,
                    tag: button_tag(code),
                    text: item.label.clone(),
                });
            }
            items(&item.items, out);
        }
    }
    let mut out: Vec<widgets_menu::PadCallout> = rows
        .iter()
        .filter_map(|row| {
            let code = row.code?;
            Some(widgets_menu::PadCallout {
                code,
                tag: button_tag(code),
                text: match row.binding {
                    Binding::Trigger => "Segurar: abrir o menu",
                    Binding::Switcher => "Segurar: Alt+Tab",
                    Binding::Toggle => "Modo mouse",
                }
                .to_owned(),
            })
        })
        .collect();
    items(&menu.items, &mut out);
    // Um botão, uma chamada (a primeira função dele).
    let mut seen = Vec::new();
    out.retain(|c| {
        let fresh = !seen.contains(&c.code);
        seen.push(c.code);
        fresh
    });
    out
}

/// Devolve (clicou em "Trocar", a linha está sob o ponteiro).
fn pad_binding_row(
    ui: &mut egui::Ui,
    row: &crate::pad_section::BindingRow,
    tint: Color32,
) -> (bool, bool) {
    use crate::pad_section::Binding;
    let p = pal();
    let ctx = ui.ctx().clone();
    let waiting = match row.binding {
        Binding::Trigger => crate::pad_section::trigger_waiting(&ctx),
        Binding::Switcher => crate::pad_section::switcher_waiting(&ctx),
        Binding::Toggle => crate::pad_mouse_section::toggle_waiting(&ctx),
    };
    let mut clicked = false;
    let frame = egui::Frame::new()
        .fill(p.panel)
        .stroke(Stroke::new(p.border_width.max(1.0), p.border))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let galley = ui.painter().layout_no_wrap(
                    row.tag.clone(),
                    FontId::proportional(12.0),
                    widgets_menu::readable_ink_on(tint),
                );
                let width = (galley.size().x + 12.0).max(28.0);
                let (tag, _) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::hover());
                let fill = if row.code.is_some() {
                    tint
                } else {
                    p.surface_2
                };
                let ink = if row.code.is_some() {
                    widgets_menu::readable_ink_on(tint)
                } else {
                    p.muted
                };
                ui.painter().rect_filled(tag, CornerRadius::same(8), fill);
                ui.painter().rect_stroke(
                    tag,
                    CornerRadius::same(8),
                    Stroke::new(p.border_width.max(1.0), p.border),
                    StrokeKind::Inside,
                );
                ui.painter().text(
                    tag.center(),
                    Align2::CENTER_CENTER,
                    &row.tag,
                    FontId::proportional(12.0),
                    ink,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        egui::RichText::new(row.name)
                            .size(13.0)
                            .variation("wght", 650.0)
                            .color(p.text),
                    );
                    ui.label(
                        egui::RichText::new(if waiting {
                            "Aperte o botão no controle…"
                        } else {
                            row.what
                        })
                        .size(12.0)
                        .color(p.muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if waiting { "Gravando…" } else { "Trocar" };
                    let response = ui
                        .add(
                            egui::Label::new(
                                egui::RichText::new(label)
                                    .size(12.0)
                                    .underline()
                                    .color(p.muted),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let accessible = format!("Trocar botão: {}", row.name);
                    response
                        .widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &accessible));
                    clicked = response.clicked() && !waiting;
                });
            });
        });
    (clicked, frame.response.contains_pointer())
}

fn panel_card() -> egui::Frame {
    window_style::card_frame(&pal()).inner_margin(14)
}

fn inner_card() -> egui::Frame {
    let p = pal();
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(p.border_width, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(14)
}

fn popup_frame() -> egui::Frame {
    window_style::card_frame(&pal()).inner_margin(10)
}

fn warning_banner() -> egui::Frame {
    let danger = pal().danger;
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            danger.r(),
            danger.g(),
            danger.b(),
            31,
        ))
        .stroke(Stroke::new(1.0, danger))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(10)
}

fn section_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, pal().border),
    );
}

/// Verde de confirmação com contraste >= 4.5 no escuro e no claro (Bege).
fn success_color(p: WindowPalette) -> Color32 {
    if p.dark {
        Color32::from_rgb(0x4c, 0xc3, 0x8a)
    } else {
        Color32::from_rgb(0x14, 0x61, 0x38)
    }
}

/// Bolinha amarela das mudanças não salvas, visível no escuro e no claro.
fn warning_dot_color(p: WindowPalette) -> Color32 {
    if p.dark {
        Color32::from_rgb(0xf5, 0xa6, 0x23)
    } else {
        Color32::from_rgb(0xb4, 0x69, 0x0e)
    }
}

fn friendly_icon_name(icon: Option<&str>) -> String {
    let Some(id) = icon.filter(|s| !s.trim().is_empty()) else {
        return "Sem ícone".into();
    };
    if let Some(words) = menu_model::icon_words(id) {
        words.split(',').next().unwrap_or(words).trim().to_owned()
    } else {
        "Ícone personalizado".into()
    }
}

/// Interruptor compacto na linha do cabeçalho ("Descrições").
fn inline_switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let p = pal();
    let font = FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(label.into(), font, p.text);
    let total_w = galley.size().x + 52.0;
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(total_w, 34.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            p.radius,
            window_style::focus_stroke(&p),
            StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        Pos2::new(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
    let track = Rect::from_center_size(
        Pos2::new(rect.right() - 22.0, rect.center().y),
        Vec2::new(36.0, 20.0),
    );
    let t = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    crate::widgets_shell::paint_switch(ui, track, t);
    response
        .widget_info(|| egui::WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Seletor de tema de 36 px com bolinha de cor, nome e seta para baixo.
fn theme_selector_button(
    ui: &mut egui::Ui,
    text: &str,
    dot: Color32,
    accessible: &str,
    full_width: bool,
) -> egui::Response {
    let p = pal();
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(shown(text).into_owned(), font, p.text);
    let width = if full_width {
        ui.available_width().max(120.0)
    } else {
        (galley.size().x + 48.0).clamp(110.0, 220.0)
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    ui.painter().rect_filled(rect, p.radius, p.surface);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    let stroke = if response.has_focus() {
        window_style::focus_stroke(&p)
    } else {
        Stroke::new(p.border_width, p.border)
    };
    ui.painter()
        .rect_stroke(rect, p.radius, stroke, StrokeKind::Inside);
    ui.painter()
        .circle_filled(Pos2::new(rect.left() + 14.0, rect.center().y), 4.5, dot);
    let label_r = Rect::from_min_max(
        Pos2::new(rect.left() + 25.0, rect.top()),
        Pos2::new((rect.right() - 22.0).max(rect.left() + 25.0), rect.bottom()),
    );
    paint_truncated(ui, label_r, &shown(text), 13.0, p.text, false);
    widgets::paint_chevron(
        ui.painter(),
        Pos2::new(rect.right() - 12.0, rect.center().y),
        true,
        p.muted,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, accessible));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Linha clicável de 36 px no inspetor: título à esquerda, bolinha + valor + chevron à direita.
fn theme_row_button(
    ui: &mut egui::Ui,
    title: &str,
    value: &str,
    dot: Color32,
    accessible: &str,
) -> egui::Response {
    let p = pal();
    let width = ui.available_width().max(140.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    ui.painter().rect_filled(rect, p.radius, p.panel);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    let stroke = if response.has_focus() {
        window_style::focus_stroke(&p)
    } else {
        Stroke::new(p.border_width, p.border)
    };
    ui.painter()
        .rect_stroke(rect, p.radius, stroke, StrokeKind::Inside);

    let val_galley = ui.painter().layout_no_wrap(
        shown(value).into_owned(),
        FontId::proportional(12.5),
        p.muted,
    );
    let val_w = val_galley.size().x.min(width * 0.48);
    let chev_x = rect.right() - 14.0;
    let val_right = chev_x - 10.0;
    let val_left = (val_right - val_w).max(rect.left() + 80.0);
    let dot_x = val_left - 10.0;

    let title_r = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, rect.top()),
        Pos2::new((dot_x - 10.0).max(rect.left() + 10.0), rect.bottom()),
    );
    paint_truncated(ui, title_r, title, 13.0, p.text, true);

    ui.painter()
        .circle_filled(Pos2::new(dot_x, rect.center().y), 4.0, dot);
    let val_r = Rect::from_min_max(
        Pos2::new(val_left, rect.top()),
        Pos2::new(val_right, rect.bottom()),
    );
    paint_truncated(ui, val_r, &shown(value), 12.5, p.muted, false);
    widgets::paint_chevron(
        ui.painter(),
        Pos2::new(chev_x, rect.center().y),
        true,
        p.muted,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, accessible));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Seletor de 36 px largura total para conjuntos/receitas do Estúdio.
fn dropdown_36(ui: &mut egui::Ui, value: &str, accessible: &str) -> egui::Response {
    let p = pal();
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    ui.painter().rect_filled(rect, p.radius, p.panel);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, p.radius, window_style::hover_overlay(&p));
    }
    let stroke = if response.has_focus() {
        window_style::focus_stroke(&p)
    } else {
        Stroke::new(p.border_width, p.border)
    };
    ui.painter()
        .rect_stroke(rect, p.radius, stroke, StrokeKind::Inside);
    let text_r = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, rect.top()),
        Pos2::new((rect.right() - 24.0).max(rect.left() + 10.0), rect.bottom()),
    );
    paint_truncated(ui, text_r, value, 13.0, p.text, false);
    widgets::paint_chevron(
        ui.painter(),
        Pos2::new(rect.right() - 14.0, rect.center().y),
        true,
        p.muted,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, accessible));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Linha selecionável de 52 px para conjuntos, receitas e ferramentas do Estúdio.
fn selectable_row_52(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    selected: bool,
) -> egui::Response {
    let p = pal();
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 52.0), Sense::click());
    if selected {
        ui.painter()
            .rect_filled(rect, 8.0, window_style::selected_overlay(&p));
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 8.0, window_style::hover_overlay(&p));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            8.0,
            window_style::focus_stroke(&p),
            StrokeKind::Inside,
        );
    }
    let y = rect.center().y;
    let title_r = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, rect.top() + 7.0),
        Pos2::new(rect.right() - 10.0, y + 1.0),
    );
    let sub_r = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, y + 2.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 6.0),
    );
    paint_truncated(ui, title_r, title, 13.0, p.text, selected);
    paint_truncated(ui, sub_r, subtitle, 11.5, p.muted, false);
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, selected, title));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Link discreto de ancestral no caminho (36 px, hover, foco e cursor de mão).
fn breadcrumb_link(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let p = pal();
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(14.0), p.muted);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 14.0, 36.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, window_style::hover_overlay(&p));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            6.0,
            window_style::focus_stroke(&p),
            StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        rect.center() - galley.size() / 2.0,
        galley,
        if response.hovered() { p.text } else { p.muted },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Pílula com 8 bolinhas de ocupação + "N de 8 vagas".
fn slots_pill(ui: &mut egui::Ui, used: usize) {
    let p = pal();
    let text = format!("{used} de {MAX_ITEMS_PER_LEVEL} vagas");
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(12.0), p.text);
    let dots_w = MAX_ITEMS_PER_LEVEL as f32 * 9.0;
    let total_w = 12.0 + dots_w + 8.0 + galley.size().x + 12.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, 30.0), Sense::hover());
    ui.painter().rect_filled(rect, 99.0, p.surface);
    ui.painter().rect_stroke(
        rect,
        99.0,
        Stroke::new(p.border_width, p.border),
        StrokeKind::Inside,
    );
    let y = rect.center().y;
    for i in 0..MAX_ITEMS_PER_LEVEL {
        let cx = rect.left() + 14.0 + i as f32 * 9.0;
        let fill = if i < used { p.accent } else { p.border };
        ui.painter().circle_filled(Pos2::new(cx, y), 3.0, fill);
    }
    let text_x = rect.left() + 14.0 + dots_w + 4.0;
    ui.painter()
        .galley(Pos2::new(text_x, y - galley.size().y / 2.0), galley, p.text);
}

/// Filtro do catálogo dentro do trilho (28 px, hover, foco, cursor de mão).
fn filter_chip(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let p = pal();
    let color = if active { p.text } else { p.muted };
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(12.0), color);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 16.0, 28.0), Sense::click());
    if active {
        ui.painter()
            .rect_filled(rect, 6.0, window_style::selected_overlay(&p));
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, window_style::hover_overlay(&p));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            6.0,
            window_style::focus_stroke(&p),
            StrokeKind::Inside,
        );
    }
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, active, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Linha da lista de ações (36 px, ícone 26 px na cor da categoria, "+" aparece no hover/foco).
fn catalog_row(
    ui: &mut egui::Ui,
    icons: &mut IconCache,
    entry: &CatalogEntry,
    full: bool,
    single_action_mode: bool,
    active_single: bool,
) -> bool {
    let p = pal();
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, 36.0),
        if full { Sense::hover() } else { Sense::click() },
    );
    let hovered = response.hovered();
    let focused = response.has_focus();
    let alpha = if full { 0.4 } else { 1.0 };

    if active_single {
        ui.painter()
            .rect_filled(rect, 8.0, window_style::selected_overlay(&p));
    }
    if hovered && !full {
        ui.painter()
            .rect_filled(rect, 8.0, window_style::hover_overlay(&p));
    }
    if focused {
        ui.painter().rect_stroke(
            rect,
            8.0,
            window_style::focus_stroke(&p),
            StrokeKind::Inside,
        );
    } else if active_single {
        ui.painter().rect_stroke(
            rect,
            8.0,
            Stroke::new(1.5, p.accent_ink),
            StrokeKind::Inside,
        );
    }

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 17.0, rect.center().y),
        Vec2::splat(26.0),
    );
    let cat_color = widgets_menu::category_color(entry.category, p);
    ui.painter()
        .rect_filled(icon_rect, 6.0, p.surface.gamma_multiply(alpha));
    ui.painter().rect_stroke(
        icon_rect,
        6.0,
        Stroke::new(1.0, p.border.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    paint_icon(
        icons,
        ui.painter(),
        icon_rect.shrink(5.0),
        Some(entry.icon),
        &entry.name,
        cat_color.gamma_multiply(alpha),
    );

    let show_plus = !single_action_mode && (hovered || focused) && !full;
    let right_limit = if show_plus {
        rect.right() - 28.0
    } else {
        rect.right() - 6.0
    };
    let text_rect = Rect::from_min_max(
        Pos2::new(icon_rect.right() + 8.0, rect.top()),
        Pos2::new(right_limit.max(icon_rect.right() + 8.0), rect.bottom()),
    );
    paint_truncated(
        ui,
        text_rect,
        &shown(&entry.name),
        13.0,
        p.text.gamma_multiply(alpha),
        active_single,
    );

    if show_plus {
        let plus_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 15.0, rect.center().y),
            Vec2::splat(22.0),
        );
        ui.painter().rect_filled(plus_rect, 6.0, p.surface_2);
        ui.painter().text(
            plus_rect.center(),
            Align2::CENTER_CENTER,
            "+",
            FontId::proportional(15.0),
            p.accent_ink,
        );
    }

    let label = if single_action_mode {
        format!("Escolher {}", entry.name)
    } else {
        format!("Adicionar {}", entry.name)
    };
    response.widget_info(|| {
        if single_action_mode {
            egui::WidgetInfo::selected(Role::Button, true, active_single, &label)
        } else {
            egui::WidgetInfo::labeled(Role::Button, !full, &label)
        }
    });
    let tip = if full {
        format!(
            "{}\n{}\nEste nível já tem 8 itens.",
            shown(&entry.name),
            shown(&entry.phrase)
        )
    } else {
        format!(
            "{}\n{}\nEx.: {}",
            shown(&entry.name),
            shown(&entry.phrase),
            shown(&entry.example)
        )
    };
    let response = if full {
        response.on_hover_text(tip)
    } else {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip)
    };
    !full && response.clicked()
}

/// Pinta texto numa única linha truncado com reticências em `rect`. Devolve `true` se cortou.
fn paint_truncated(
    ui: &egui::Ui,
    rect: Rect,
    text: &str,
    size: f32,
    color: Color32,
    semibold: bool,
) -> bool {
    let mut format = egui::TextFormat::simple(FontId::proportional(size), color);
    if semibold {
        format.coords = egui::epaint::text::VariationCoords::new([("wght", 600.0)]);
    }
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(0.0));
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(
        rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
        galley,
        color,
    );
    elided
}

/// Alça de arrasto com seis pontos.
fn paint_drag_handle(ui: &egui::Ui, center: Pos2, color: Color32) {
    for y in [-5.0, 0.0, 5.0] {
        for x in [-2.5, 2.5] {
            ui.painter()
                .circle_filled(center + Vec2::new(x, y), 1.4, color);
        }
    }
}

fn apply_style(ui: &mut egui::Ui) {
    let p = pal();
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(p.text);
    visuals.panel_fill = p.panel;
    visuals.extreme_bg_color = p.surface;
    visuals.selection.bg_fill = p.accent.gamma_multiply(0.6);
    visuals.selection.stroke = Stroke::new(1.0, p.accent_ink);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.weak_bg_fill = p.surface;
        widget.bg_fill = p.surface;
        widget.bg_stroke = Stroke::new(1.0, p.border);
    }
    visuals.widgets.hovered.weak_bg_fill = p.surface_2;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
}

/// Texto pronto para a Inter Latin-1 da janela, que não tem setas nem aspas curvas.
fn shown(text: &str) -> Cow<'_, str> {
    if text.chars().all(|c| (c as u32) < 0x100 || c == '…') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.replace('→', "->")
            .replace('←', "<-")
            .replace(['“', '”'], "\"")
            .replace(['‘', '’'], "'")
            .replace('—', "-")
            .replace('›', "»")
            .replace('‹', "«"),
    )
}

fn color(rgba: Rgba) -> Color32 {
    let [r, g, b, a] = rgba.rgba();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn count_label(count: usize) -> String {
    if count == 1 {
        "1 item".into()
    } else {
        format!("{count} itens")
    }
}

/// Corta o texto com reticências para caber em `max_width`.
fn fit(painter: &egui::Painter, text: &str, size: f32, max_width: f32) -> String {
    let font = FontId::proportional(size);
    let text = shown(text).into_owned();
    let width = |t: &str| {
        painter
            .layout_no_wrap(t.to_owned(), font.clone(), pal().text)
            .size()
            .x
    };
    if width(&text) <= max_width {
        return text;
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        if width(&candidate) <= max_width {
            return candidate;
        }
    }
    "…".into()
}

/// Ponto único do ícone de um item: o glyph do ToolBox (tingido com `tint`) ou o ícone do
/// tema do sistema, ambos rasterizados uma vez e guardados em [`IconCache`]. Sem nenhum dos
/// dois, a inicial do nome num quadrado. Devolve de onde veio o desenho.
fn paint_icon(
    icons: &mut IconCache,
    painter: &egui::Painter,
    rect: Rect,
    icon: Option<&str>,
    label: &str,
    tint: Color32,
) -> Option<IconSource> {
    paint_icon_as(icons, painter, rect, IconOf::Name(icon), label, tint)
}

/// Ícone de um item do menu, com a mesma regra do radial
/// ([`toolbox_linux::icons::item_glyph`]): abrir app e janelas mostram o ícone do app, mesmo
/// quando o nome tem glyph; uma ação com a gaveta mostra a pasta aberta.
fn paint_item_icon(
    icons: &mut IconCache,
    painter: &egui::Painter,
    rect: Rect,
    item: &MenuItem,
    tint: Color32,
) -> Option<IconSource> {
    let of = if toolbox_linux::icons::keeps_app_icon(item) {
        IconOf::App(item.icon.as_deref())
    } else {
        let glyph = toolbox_linux::icons::item_glyph(item).map(|g| g.name);
        IconOf::Name(glyph.or(item.icon.as_deref()))
    };
    paint_icon_as(icons, painter, rect, of, &item.label, tint)
}

/// De onde [`paint_icon_as`] tira o desenho.
enum IconOf<'a> {
    /// Glyph do nome (ou apelido) se houver; senão, o tema do sistema.
    Name(Option<&'a str>),
    /// Só o tema do sistema: ícone de aplicativo.
    App(Option<&'a str>),
}

fn paint_icon_as(
    icons: &mut IconCache,
    painter: &egui::Painter,
    rect: Rect,
    of: IconOf<'_>,
    label: &str,
    tint: Color32,
) -> Option<IconSource> {
    let ctx = painter.ctx();
    let side = rect.width().min(rect.height());
    let side_px = (side * ctx.pixels_per_point()).round() as u32;
    let texture = match of {
        IconOf::Name(icon) => icons.texture(ctx, icon, side_px, tint),
        IconOf::App(icon) => icons.app_texture(ctx, icon, side_px),
    };
    if let Some(texture) = texture {
        painter.image(
            texture.handle.id(),
            Rect::from_center_size(rect.center(), Vec2::splat(side)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        return Some(texture.source);
    }
    let initial = label
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default();
    painter.rect_stroke(
        rect.shrink(1.0),
        CornerRadius::same(6),
        Stroke::new(1.5, tint),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        shown(&initial),
        FontId::proportional(rect.height() * 0.5),
        tint,
    );
    None
}

/// Miniatura clicável do seletor de ícones: raio 12, desenho em cima, nome amigável embaixo.
fn icon_tile(
    icons: &mut IconCache,
    ui: &mut egui::Ui,
    icon: Option<&str>,
    caption: &str,
    on: bool,
) -> egui::Response {
    const TILE: Vec2 = Vec2::new(72.0, 64.0);
    let p = pal();
    let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(12),
        if on { p.surface_2 } else { p.surface },
    );
    if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(12),
            window_style::hover_overlay(&p),
        );
    }
    let stroke = if response.has_focus() {
        window_style::focus_stroke(&p)
    } else if on {
        Stroke::new(2.0, p.accent_ink)
    } else {
        Stroke::new(1.0, p.border)
    };
    painter.rect_stroke(rect, CornerRadius::same(12), stroke, StrokeKind::Inside);
    let icon_rect = Rect::from_center_size(rect.center() - Vec2::new(0.0, 9.0), Vec2::splat(26.0));
    if icon.is_some() {
        let tint = if on { p.accent } else { p.text };
        paint_icon(icons, painter, icon_rect, icon, caption, tint);
    } else {
        dashed_rect(painter, icon_rect.shrink(2.0), p.muted);
    }
    let name = fit(painter, caption, 11.0, TILE.x - 10.0);
    painter.text(
        rect.center_bottom() - Vec2::new(0.0, 11.0),
        Align2::CENTER_CENTER,
        name,
        FontId::proportional(11.0),
        if on { p.text } else { p.muted },
    );
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, on, caption));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn dashed_rect(painter: &egui::Painter, rect: Rect, tint: Color32) {
    let stroke = Stroke::new(1.5, tint.gamma_multiply(0.6));
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
        rect.left_top(),
    ];
    painter.extend(egui::Shape::dashed_line(&corners, stroke, 5.0, 4.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// O editor mostra cada item com a cara que ele tem no radial: abrir app com o ícone do
    /// app (mesmo que o nome tenha glyph), ação com glyph e ação de pasta com a pasta aberta.
    #[test]
    fn editor_icons_follow_the_radial_rule_for_apps() {
        use toolbox_core::Action;
        let ctx = egui::Context::default();
        let (mut icons, calls) = crate::icon_cache::tests::cache();
        let painter =
            egui::Painter::new(ctx.clone(), egui::LayerId::background(), Rect::EVERYTHING);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(32.0));
        let item = |icon: &str, action: Option<Action>| MenuItem {
            label: "Item".into(),
            icon: Some(icon.into()),
            action,
            items: vec![],
            description: None,
            highlight: None,
            theme: None,
            key: None,
            pad_button: None,
        };
        let terminal = item(
            "utilities-terminal",
            Some(Action::Launch {
                command: vec!["konsole".into()],
            }),
        );
        let mut paint =
            |item: &MenuItem| paint_item_icon(&mut icons, &painter, rect, item, Color32::WHITE);
        assert_eq!(paint(&terminal), Some(IconSource::System));
        assert_eq!(
            paint(&item("utilities-terminal", Some(Action::Repeat))),
            Some(IconSource::Glyph)
        );
        let folder = item("folder", Some(Action::OpenPath { path: "~".into() }));
        assert_eq!(paint(&folder), Some(IconSource::Glyph));
        assert_eq!(*calls.borrow(), [("utilities-terminal".to_owned(), 32)]);
    }

    #[test]
    fn shown_replaces_glyphs_missing_from_the_font() {
        assert_eq!(shown("YAML → JSON"), "YAML -> JSON");
        assert_eq!(shown("“Oi” — tchau"), "\"Oi\" - tchau");
        assert!(matches!(shown("Abrir site…"), Cow::Borrowed(_)));
        assert!(matches!(shown("Ação · gaveta"), Cow::Borrowed(_)));
    }
}

#[cfg(test)]
mod phase6_tests {
    use super::*;

    #[test]
    fn review_inherit_is_the_first_theme_card() {
        let catalog = toolbox_radial::builtin_catalog();
        let mut page = MenuPage::new(
            toolbox_core::config::default_menu(),
            DictationMode::parse("natural").unwrap(),
            true,
        );
        page.refresh_themes(&catalog);
        let cards = page.theme_cards("pixel");
        let (name, title, _) = &cards[0];
        assert_eq!(*name, None);
        assert!(title.starts_with("Herdar ("), "{title}");
        assert_eq!(cards.len(), page.themes.len() + 1);
        assert!(cards[1..].iter().all(|(name, ..)| name.is_some()));
    }

    #[test]
    fn review_saving_keeps_the_open_drawer_and_the_selection() {
        let dir = std::env::temp_dir().join(format!("toolbox-menu-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let mut app = crate::test_settings(path).unwrap();
        let drawer = app
            .menu_page
            .model
            .menu()
            .items
            .iter()
            .position(|item| is_drawer(item) && !item.items.is_empty())
            .expect("o menu de fábrica tem uma gaveta com itens");
        assert!(app.menu_page.model.open(drawer));
        app.menu_page.model.select(Some(0));
        assert!(app.menu_page.model.rename(0, "Outro nome"));
        let reloads = crate::fake_reloads();
        app.save_all();
        assert!(!app.has_pending(), "{}", app.status);
        assert_eq!(app.menu_page.model.path(), [drawer]);
        assert_eq!(app.menu_page.model.selected(), Some(0));
        assert_eq!(crate::fake_reloads(), reloads + 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn menu_theme_preferences_save_and_common_undo() {
        let dir = std::env::temp_dir().join(format!("toolbox-menu-themes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let mut app = crate::test_settings(path.clone()).unwrap();
        app.menu_page
            .model
            .set_button_theme(SideButton::Forward, Some("pixel".into()));
        let history = app
            .menu_page
            .model
            .menu()
            .items
            .iter()
            .position(|i| matches!(i.action, Some(toolbox_core::Action::ClipboardHistory)));
        let entry = app
            .menu_page
            .entries
            .iter()
            .find(|e| {
                matches!(
                    e.kind,
                    EntryKind::Action(toolbox_core::Action::ClipboardHistory)
                )
            })
            .unwrap()
            .clone();
        let index = match history {
            Some(index) => index,
            None => {
                while app.menu_page.model.is_full() {
                    app.menu_page.model.request_removal(0);
                    app.menu_page.model.confirm_removal();
                }
                app.menu_page.model.add(&entry).unwrap()
            }
        };
        app.menu_page
            .model
            .set_item_theme(&[index], Some("noturno".into()));
        assert!(app.section_pending(crate::Section::Menu));
        app.save_all();
        let saved =
            toolbox_core::Config::from_toml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.buttons.theme.forward.as_deref(), Some("pixel"));
        assert_eq!(saved.buttons.theme.back, None);
        assert_eq!(saved.clipboard.theme, "noturno");
        assert!(!app.has_pending());
        app.menu_page
            .model
            .set_button_theme(SideButton::Back, Some("bauhaus".into()));
        app.undo_all();
        assert_eq!(app.menu_page.model.button_themes.back, None);
        assert_eq!(
            app.menu_page.model.button_themes.forward.as_deref(),
            Some("pixel")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod polish_tests {
    use super::*;
    use toolbox_core::snippets::Snippet;
    use toolbox_core::{Action, Config};

    thread_local! {
        /// Config que a aba Controle edita nos testes (um por teste, porque cada teste roda na
        /// sua thread).
        static PAD_CONFIG: std::cell::RefCell<Config> = std::cell::RefCell::new(Config::default());
    }

    fn test_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        ctx.enable_accesskit();
        window_style::set_current(&ctx, window_style::COMANDO);
        ctx
    }

    fn run_page(
        ctx: &egui::Context,
        page: &mut MenuPage,
        catalog: &ThemeCatalog,
        studio: &StudioConfig,
        size: Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                PAD_CONFIG.with_borrow_mut(|config| {
                    page.ui(ui, catalog, "toolbox", studio, config);
                });
            },
        );
        output.textures_delta.clear();
        output
    }

    fn flat_shapes(output: &egui::FullOutput) -> Vec<egui::Shape> {
        fn walk(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(list) => list.iter().for_each(|s| walk(s, out)),
                other => out.push(other.clone()),
            }
        }
        let mut out = Vec::new();
        output.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    }

    /// Roda um quadro sem descartar as texturas enviadas e devolve uma função que lê o pixel
    /// do desenho (imagem rasterizada) num ponto da tela.
    fn drawing_pixel(
        ctx: &egui::Context,
        page: &mut MenuPage,
        catalog: &ThemeCatalog,
        studio: &StudioConfig,
        size: Vec2,
    ) -> impl Fn(Pos2) -> Color32 {
        // Esvazia o cache para o quadro enviar a imagem de novo.
        ctx.data_mut(|d| d.clear());
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                PAD_CONFIG.with_borrow_mut(|config| {
                    page.ui(ui, catalog, "toolbox", studio, config);
                });
            },
        );
        let images: Vec<(egui::TextureId, egui::ColorImage)> = output
            .textures_delta
            .set
            .iter()
            .flat_map(|(id, deltas)| deltas.iter().map(move |delta| (*id, delta)))
            .filter_map(|(id, delta)| match &delta.image {
                egui::ImageData::Color(image) if delta.pos.is_none() => {
                    Some((id, (**image).clone()))
                }
                _ => None,
            })
            .collect();
        output.textures_delta.clear();
        let meshes: Vec<(egui::TextureId, Rect)> = flat_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Mesh(mesh) => Some((mesh.texture_id, mesh.calc_bounds())),
                _ => None,
            })
            .collect();
        move |at: Pos2| {
            let (id, rect) = meshes
                .iter()
                .find(|(id, rect)| rect.contains(at) && images.iter().any(|(i, _)| i == id))
                .copied()
                .expect("desenho sob o ponto");
            let image = &images.iter().find(|(i, _)| *i == id).unwrap().1;
            let [w, h] = image.resolution();
            let x = ((at.x - rect.left()) / rect.width() * w as f32) as usize;
            let y = ((at.y - rect.top()) / rect.height() * h as f32) as usize;
            image.pixels()[y.min(h - 1) * w + x.min(w - 1)]
        }
    }

    fn painted_texts(output: &egui::FullOutput) -> Vec<(String, Rect, Color32)> {
        flat_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => {
                    let rect = text.visual_bounding_rect();
                    let color = text
                        .galley
                        .job
                        .sections
                        .first()
                        .map_or(text.fallback_color, |s| s.format.color);
                    let color = if color == Color32::PLACEHOLDER {
                        text.fallback_color
                    } else {
                        color
                    };
                    Some((text.galley.text().to_owned(), rect, color))
                }
                _ => None,
            })
            .collect()
    }

    fn find_node(
        output: &egui::FullOutput,
        predicate: impl Fn(&egui::accesskit::Node) -> bool,
    ) -> Option<(egui::accesskit::NodeId, Rect)> {
        let tree = output.platform_output.accesskit_update.as_ref()?;
        tree.nodes.iter().find_map(|(id, node)| {
            if !predicate(node) {
                return None;
            }
            let b = node.bounds()?;
            Some((
                *id,
                Rect::from_min_max(
                    Pos2::new(b.x0 as f32, b.y0 as f32),
                    Pos2::new(b.x1 as f32, b.y1 as f32),
                ),
            ))
        })
    }

    fn find_label(output: &egui::FullOutput, label: &str) -> Option<Rect> {
        find_node(output, |node| node.label() == Some(label)).map(|(_, rect)| rect)
    }

    fn click_at(
        ctx: &egui::Context,
        page: &mut MenuPage,
        catalog: &ThemeCatalog,
        studio: &StudioConfig,
        size: Vec2,
        pos: Pos2,
    ) -> egui::FullOutput {
        run_page(
            ctx,
            page,
            catalog,
            studio,
            size,
            vec![egui::Event::PointerMoved(pos)],
        );
        for pressed in [true, false] {
            run_page(
                ctx,
                page,
                catalog,
                studio,
                size,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        run_page(ctx, page, catalog, studio, size, vec![])
    }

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
    fn inspector_fields_have_36px_and_fit_width() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let mut menu = toolbox_core::config::default_menu();
        menu.items[0].label = "Nome extremamente comprido para testar se o campo e o cabeçalho do inspetor nunca estouram".into();
        menu.items[0].description = Some(
            "Descrição muito comprida explicando em detalhes o que esta ação faz quando o usuário escolhe ela no menu radial em qualquer aplicativo."
                .into(),
        );
        let mut page = MenuPage::new(menu, DictationMode::Plain, true);
        page.select_for_tests(0);
        let ctx = test_ctx();
        let size = Vec2::new(1120.0, 860.0);
        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

        let name_rect = find_node(&output, |n| {
            n.role() == Role::TextInput && n.label().is_some_and(|l| l == "Nome")
        })
        .expect("campo Nome no inspetor")
        .1;
        let desc_rect = find_node(&output, |n| {
            n.role() == Role::TextInput
                && n.label()
                    .is_some_and(|l| l == "Descrição" || l.starts_with("Descrição"))
        })
        .expect("campo Descrição no inspetor")
        .1;

        assert!(
            (name_rect.height() - 36.0).abs() <= 2.0,
            "altura do campo Nome deve ser 36 px, veio {}",
            name_rect.height()
        );
        assert!(
            (54.0..=68.0).contains(&desc_rect.height()),
            "altura do campo Descrição deve ficar entre 56 e 64 px, veio {}",
            desc_rect.height()
        );
        assert!(
            desc_rect.top() >= name_rect.bottom(),
            "Nome ({name_rect:?}) e Descrição ({desc_rect:?}) se sobrepõem"
        );
        assert!(
            name_rect.right() <= size.x + 1.0 && desc_rect.right() <= size.x + 1.0,
            "campos estouram largura: nome={name_rect:?}, desc={desc_rect:?}"
        );
    }

    #[test]
    fn icon_row_shows_friendly_name_and_tooltip_id() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let mut menu = Menu::default();
        menu.items.push(MenuItem {
            label: "Frases".into(),
            icon: Some("insert-text".into()),
            action: Some(Action::Snippets),
            items: Vec::new(),
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        });
        let mut page = MenuPage::new(menu, DictationMode::Plain, true);
        page.select_for_tests(0);
        let ctx = test_ctx();
        let size = Vec2::new(1120.0, 860.0);
        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

        let texts = painted_texts(&output);
        assert!(
            texts.iter().any(|(t, _, _)| t == "Frases prontas"),
            "nome amigável do ícone ausente: {:?}",
            texts.iter().map(|(t, _, _)| t).collect::<Vec<_>>()
        );
        assert!(
            !texts.iter().any(|(t, _, _)| t.contains("insert-text")),
            "id técnico insert-text não deve aparecer fora do tooltip"
        );
        let swap_rect = find_label(&output, "Trocar…").expect("botão Trocar…");
        assert!(
            (swap_rect.height() - 36.0).abs() <= 2.0,
            "botão Trocar… deve ter 36 px, veio {}",
            swap_rect.height()
        );

        let friendly_rect = texts
            .iter()
            .find(|(t, _, _)| t == "Frases prontas")
            .unwrap()
            .1;
        // Hover sobre o nome amigável revela o id técnico no tooltip.
        ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        run_page(
            &ctx,
            &mut page,
            &catalog,
            &studio,
            size,
            vec![egui::Event::PointerMoved(friendly_rect.center())],
        );
        let hovered = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let hovered_texts = painted_texts(&hovered);
        assert!(
            hovered_texts
                .iter()
                .any(|(txt, _, _)| txt.contains("insert-text")),
            "tooltip deve mostrar o id técnico insert-text: {:?}",
            hovered_texts
                .iter()
                .map(|(txt, _, _)| txt)
                .collect::<Vec<_>>()
        );

        // Clicar em Trocar… abre o seletor com busca e opção fixa Sem ícone.
        let opened = click_at(&ctx, &mut page, &catalog, &studio, size, swap_rect.center());
        assert!(
            find_label(&opened, "Sem ícone").is_some(),
            "seletor de ícones deve oferecer opção fixa Sem ícone"
        );
        assert!(
            find_node(&opened, |n| n.label() == Some("Buscar ícone")).is_some(),
            "seletor de ícones deve ter busca"
        );
    }

    #[test]
    fn breadcrumb_ancestors_clickable_and_slots_pill() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let menu = toolbox_core::config::default_menu();
        let drawer = menu
            .items
            .iter()
            .position(is_drawer)
            .expect("menu de fábrica tem uma gaveta");
        let mut page = MenuPage::new(menu, DictationMode::Plain, true);
        assert!(page.model.open(drawer));
        let ctx = test_ctx();
        let size = Vec2::new(1120.0, 860.0);
        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

        let expected = format!("{} de {MAX_ITEMS_PER_LEVEL} vagas", page.model.used());
        let texts = painted_texts(&output);
        let pill_text = texts
            .iter()
            .find(|(t, _, _)| t == &expected)
            .expect("pílula com 'N de 8 vagas'");
        let dots = flat_shapes(&output)
            .into_iter()
            .filter(|s| {
                matches!(
                    s,
                    egui::Shape::Circle(c)
                        if (c.center.y - pill_text.1.center().y).abs() <= 8.0
                            && c.radius >= 2.0
                            && c.radius <= 5.0
                )
            })
            .count();
        assert!(
            dots >= MAX_ITEMS_PER_LEVEL,
            "pílula deve desenhar 8 bolinhas de vagas, achou {dots}"
        );

        let root_btn = find_label(&output, menu_model::ROOT_NAME)
            .expect("ancestral Menu principal clicável no caminho");
        click_at(&ctx, &mut page, &catalog, &studio, size, root_btn.center());
        assert!(
            page.model.path().is_empty(),
            "clicar no ancestral deve voltar ao menu principal"
        );
    }

    #[test]
    fn catalog_rows_and_plus_on_hover() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let menu = Menu::default();
        let mut page = MenuPage::new(menu, DictationMode::Plain, true);
        let ctx = test_ctx();
        let size = Vec2::new(1120.0, 860.0);
        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let idle = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

        let idle_texts = painted_texts(&idle);
        assert!(
            idle_texts.iter().any(|(t, _, _)| t == "Catálogo"),
            "cabeçalho Catálogo ausente"
        );
        assert!(
            idle_texts.iter().any(|(t, _, _)| t == "TEXTO"),
            "grupo em maiúsculas TEXTO ausente"
        );
        let add_btn = find_label(&idle, "Adicionar Copiar").expect("controle Adicionar Copiar");
        assert!(
            (add_btn.height() - 36.0).abs() <= 4.0,
            "linha do catálogo deve ter ~36 px, veio {}",
            add_btn.height()
        );
        // Só dentro da linha: o "+" das vagas livres do painel do centro pode cair na mesma
        // altura.
        let row_left = add_btn.left();
        let has_plus_on_row = |out: &egui::FullOutput, row_y: f32, row_x_max: f32| {
            painted_texts(out).into_iter().any(|(t, r, _)| {
                t == "+"
                    && (r.center().y - row_y).abs() <= 14.0
                    && r.center().x <= row_x_max + 4.0
                    && r.center().x >= row_left - 4.0
            })
        };
        assert!(
            !has_plus_on_row(&idle, add_btn.center().y, add_btn.right()),
            "o '+' não deve aparecer sem hover na linha do catálogo"
        );

        let hovered = run_page(
            &ctx,
            &mut page,
            &catalog,
            &studio,
            size,
            vec![egui::Event::PointerMoved(add_btn.center())],
        );
        assert!(
            has_plus_on_row(&hovered, add_btn.center().y, add_btn.right()),
            "o '+' deve aparecer no hover da linha do catálogo"
        );

        click_at(&ctx, &mut page, &catalog, &studio, size, add_btn.center());
        assert_eq!(page.model.used(), 1, "clicar no '+' deve adicionar ao menu");
    }

    #[test]
    fn phrases_inspector_card_lists_phrases_and_opens_page() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let config = Config {
            snippets: vec![
                Snippet {
                    name: "Saudação".into(),
                    text: "Bom dia, tudo bem?".into(),
                },
                Snippet {
                    name: "Assinatura".into(),
                    text: "Abraços, Ana".into(),
                },
            ],
            menu: Menu {
                items: vec![MenuItem {
                    label: "Frases".into(),
                    icon: Some("insert-text".into()),
                    action: Some(Action::Snippets),
                    items: Vec::new(),
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                }],
            },
            ..Config::default()
        };
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        page.select_for_tests(0);
        let ctx = test_ctx();
        let size = Vec2::new(1120.0, 860.0);
        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

        let texts = painted_texts(&output);
        assert!(
            texts.iter().any(|(t, _, _)| t == "SUAS FRASES · 2"),
            "cabeçalho SUAS FRASES · 2 ausente: {:?}",
            texts.iter().map(|(t, _, _)| t).collect::<Vec<_>>()
        );
        assert!(
            texts.iter().any(|(t, _, _)| t.contains("Saudação")),
            "primeira frase deve aparecer no cartão"
        );
        assert!(
            texts.iter().any(|(t, _, _)| t.contains("Assinatura")),
            "segunda frase deve aparecer no cartão"
        );

        let edit_btn = find_label(&output, "Editar frases…").expect("botão Editar frases…");
        assert!(
            (edit_btn.height() - 36.0).abs() <= 2.0,
            "Editar frases… deve ter 36 px, veio {}",
            edit_btn.height()
        );
        click_at(&ctx, &mut page, &catalog, &studio, size, edit_btn.center());
        assert_eq!(page.take_edit_phrases(), Some(None));
    }

    #[test]
    fn menu_page_light_theme_has_contrast() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let config = Config::default();
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        page.select_for_tests(0);
        page.notice = "\"Copiar\" entrou na vaga 1.".into();
        let ctx = test_ctx();
        let bege = window_style::BEGE;
        window_style::set_current(&ctx, bege);
        let size = Vec2::new(1120.0, 860.0);

        for view in [View::Radial, View::List] {
            page.view = view;
            run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
            let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

            let texts = painted_texts(&output);
            assert!(!texts.is_empty());
            for (text, _, ink) in &texts {
                if text.trim().is_empty() {
                    continue;
                }
                let best = [bege.panel, bege.surface, bege.surface_2, bege.accent]
                    .into_iter()
                    .map(|bg| contrast(*ink, bg))
                    .fold(0.0_f32, f32::max);
                assert!(
                    best >= 4.5,
                    "contraste insuficiente no tema claro Bege ({view:?}) para \"{text}\" (cor {ink:?}, melhor={best:.2})"
                );
            }
            let shapes = flat_shapes(&output);
            let has_panel = shapes
                .iter()
                .any(|s| matches!(s, egui::Shape::Rect(r) if r.fill == bege.panel));
            let has_surface = shapes
                .iter()
                .any(|s| matches!(s, egui::Shape::Rect(r) if r.fill == bege.surface));
            assert!(has_panel && has_surface, "paleta Bege não foi aplicada");
        }
        window_style::set_current(&ctx, window_style::COMANDO);
    }

    #[test]
    fn narrow_900px_stacks_without_clipping() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let config = Config::default();
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        page.select_for_tests(0);
        let ctx = test_ctx();
        // 900 px de janela (ou ~640 px úteis após barra lateral): ambos empilham em 1 coluna.
        for width in [900.0, 640.0] {
            for view in [View::Radial, View::List] {
                page.view = view;
                // Alta o bastante para o catálogo, abaixo do mouse, do anel e do inspetor.
                let size = Vec2::new(width, 2400.0);
                run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
                let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

                let catalog_hdr = painted_texts(&output)
                    .into_iter()
                    .find(|(t, _, _)| t == "Catálogo")
                    .expect("Catálogo visível")
                    .1;
                let name_field = find_node(&output, |n| {
                    n.role() == Role::TextInput && n.label() == Some("Nome")
                })
                .expect("campo Nome no inspetor")
                .1;
                // Em 1 coluna empilhada, Catálogo e Inspetor ficam alinhados em X (não lado a lado).
                assert!(
                    (catalog_hdr.left() - name_field.left()).abs() < 40.0,
                    "em {width} px ({view:?}) deve empilhar em 1 coluna: catalog={catalog_hdr:?}, insp={name_field:?}"
                );
                assert!(
                    name_field.right() <= width + 1.0,
                    "inspetor cortado em {width} px ({view:?}): {name_field:?}"
                );
                if let Some(tree) = &output.platform_output.accesskit_update {
                    for (_, node) in &tree.nodes {
                        if let Some(b) = node.bounds()
                            && b.x1 > b.x0
                        {
                            assert!(
                                b.x1 as f32 <= width + 2.0,
                                "controle {:?} estoura {width} px ({view:?}): {b:?}",
                                node.label()
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn footer_height_stable_with_error() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let mut menu = Menu::default();
        menu.items.push(MenuItem {
            label: "Terminal".into(),
            icon: Some("utilities-terminal".into()),
            action: Some(Action::Launch {
                command: vec!["konsole".into()],
            }),
            items: Vec::new(),
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        });
        let mut page = MenuPage::new(menu, DictationMode::Plain, true);
        page.select_for_tests(0);
        let ctx = test_ctx();
        let size = Vec2::new(1120.0, 860.0);

        let footer_rect = |out: &egui::FullOutput| {
            let undo = find_label(out, "Desfazer").expect("botão Desfazer no rodapé");
            flat_shapes(out)
                .into_iter()
                .filter_map(|s| match s {
                    egui::Shape::Rect(r)
                        if r.rect.width() > 600.0
                            && r.rect.contains(undo.center())
                            && r.rect.bottom() >= size.y - 4.0 =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .min_by(|a, b| a.height().total_cmp(&b.height()))
                .expect("retângulo do rodapé")
        };

        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let clean = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let clean_rect = footer_rect(&clean);

        // Com mudança válida.
        page.model.rename(0, "Terminal renomeado");
        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let dirty = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let dirty_rect = footer_rect(&dirty);

        // Provoca erro de validação (rascunho inválido).
        let mut invalid = page.model.action_fields(0).unwrap();
        invalid
            .as_table_mut()
            .unwrap()
            .insert("command".into(), toml::Value::Array(vec![]));
        assert!(!page.model.edit_action_fields(0, invalid));

        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let with_error = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let err_rect = footer_rect(&with_error);

        let err_texts = painted_texts(&with_error);
        assert!(
            err_texts
                .iter()
                .any(|(t, _, c)| t.contains("Falta corrigir")
                    && *c == window_style::COMANDO.danger_text),
            "erro deve aparecer em danger_text no rodapé"
        );
        assert!(
            (clean_rect.height() - dirty_rect.height()).abs() <= 0.5,
            "altura do rodapé mudou ao editar: limpo={}, sujo={}",
            clean_rect.height(),
            dirty_rect.height()
        );
        assert!(
            (clean_rect.height() - err_rect.height()).abs() <= 0.5,
            "altura do rodapé mudou com erro: sem erro={}, com erro={}",
            clean_rect.height(),
            err_rect.height()
        );
    }

    #[test]
    fn mouse_buttons_select_and_show_sentence() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let config = Config::default();
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        let ctx = test_ctx();
        let size = Vec2::new(1220.0, 860.0);
        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

        let front = find_label(&output, "Botão da frente").expect("botão clicável Botão da frente");
        let back = find_label(&output, "Botão de trás").expect("botão clicável Botão de trás");
        // Botão da frente fica acima do Botão de trás no mouse anotado.
        assert!(
            front.center().y < back.center().y,
            "Botão da frente ({front:?}) deve ficar acima de Botão de trás ({back:?})"
        );
        let texts = painted_texts(&output);
        assert!(
            texts
                .iter()
                .any(|(t, _, _)| t == "Segurar abre o menu radial"),
            "frase do botão de trás ausente: {:?}",
            texts.iter().map(|(t, _, _)| t).collect::<Vec<_>>()
        );
        assert!(
            texts.iter().any(|(t, _, _)| t == "Segurar faz Ditado"),
            "frase do botão da frente ausente: {:?}",
            texts.iter().map(|(t, _, _)| t).collect::<Vec<_>>()
        );

        // Clique real no Botão da frente seleciona ele e persiste no quadro seguinte.
        let after = click_at(&ctx, &mut page, &catalog, &studio, size, front.center());
        assert_eq!(page.button, SideButton::Forward);
        let next = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        assert_eq!(page.button, SideButton::Forward);
        drop(after);
        // O desenho é uma textura: confere o pixel dela sob os dois botões, num contexto novo
        // (o primeiro quadro envia a imagem ao egui).
        let accent = window_style::COMANDO.accent;
        let ctx2 = test_ctx();
        run_page(&ctx2, &mut page, &catalog, &studio, size, vec![]);
        let pixel = drawing_pixel(&ctx2, &mut page, &catalog, &studio, size);
        let near = |a: Color32, b: Color32| {
            a.r().abs_diff(b.r()) < 8 && a.g().abs_diff(b.g()) < 8 && a.b().abs_diff(b.b()) < 8
        };
        let (front_px, back_px) = (pixel(front.center()), pixel(back.center()));
        assert!(
            near(front_px, accent),
            "botão da frente ativo deve ficar preenchido com accent: {front_px:?}"
        );
        assert!(!near(back_px, accent), "o de trás não: {back_px:?}");
        assert!(
            find_label(&next, "Menu radial").is_some()
                && find_label(&next, "Uma ação").is_some()
                && find_label(&next, "Atalho").is_some(),
            "trilho de 3 modos deve estar visível abaixo do mouse"
        );
    }

    #[test]
    fn mode_switch_writes_role() {
        let dir = std::env::temp_dir().join(format!("toolbox-d1-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# meu config d1\n[buttons.back] # trás\ntype = \"radial_menu\"\n[buttons.forward] # frente\ntype = \"dictation\"\n",
        )
        .unwrap();
        let mut app = crate::test_settings(path.clone()).unwrap();
        app.section = crate::Section::Menu;
        let studio = StudioConfig::default();
        let ctx = test_ctx();
        let size = Vec2::new(1220.0, 860.0);

        run_page(
            &ctx,
            &mut app.menu_page,
            &app.catalog,
            &studio,
            size,
            vec![],
        );
        let out = run_page(
            &ctx,
            &mut app.menu_page,
            &app.catalog,
            &studio,
            size,
            vec![],
        );
        let front = find_label(&out, "Botão da frente").expect("Botão da frente");
        let out = click_at(
            &ctx,
            &mut app.menu_page,
            &app.catalog,
            &studio,
            size,
            front.center(),
        );
        let keys_tab = find_label(&out, "Atalho").expect("modo Atalho");
        let after = click_at(
            &ctx,
            &mut app.menu_page,
            &app.catalog,
            &studio,
            size,
            keys_tab.center(),
        );
        assert!(
            painted_texts(&after)
                .iter()
                .any(|(t, _, _)| t == "Segurar aperta Alt+Tab"),
            "frase do atalho ausente"
        );

        assert!(app.section_pending(crate::Section::Menu));
        app.save_all();
        assert!(!app.has_pending(), "{}", app.status);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("# meu config d1"), "{raw}");
        assert!(raw.contains("# frente"), "{raw}");
        let saved = Config::from_toml_str(&raw).unwrap();
        assert_eq!(
            saved.buttons.forward,
            ButtonRole::Action {
                action: Action::Keys {
                    combo: "Alt+Tab".into()
                }
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }

    /// Aperta e solta, como um dedo de verdade (sem soltar, o egui marca repetição).
    fn tap(code: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        vec![key(code, true, modifiers), key(code, false, modifiers)]
    }

    struct Rig {
        ctx: egui::Context,
        page: MenuPage,
        catalog: ThemeCatalog,
        studio: StudioConfig,
        out: egui::FullOutput,
    }

    impl Rig {
        const SIZE: Vec2 = Vec2::new(1220.0, 1400.0);

        fn new(config: &Config) -> Self {
            let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
            page.load_theme_preferences(config);
            let mut rig = Self {
                ctx: test_ctx(),
                page,
                catalog: toolbox_radial::builtin_catalog(),
                studio: StudioConfig::default(),
                out: Default::default(),
            };
            rig.run(vec![]);
            rig.run(vec![]);
            rig
        }

        fn run(&mut self, events: Vec<egui::Event>) {
            self.out = run_page(
                &self.ctx,
                &mut self.page,
                &self.catalog,
                &self.studio,
                Self::SIZE,
                events,
            );
        }

        fn click(&mut self, label: &str) {
            let rect = find_label(&self.out, label).unwrap_or_else(|| panic!("sem {label}"));
            self.out = click_at(
                &self.ctx,
                &mut self.page,
                &self.catalog,
                &self.studio,
                Self::SIZE,
                rect.center(),
            );
        }

        fn painted(&self, text: &str) -> Vec<Rect> {
            painted_texts(&self.out)
                .into_iter()
                .filter(|(t, _, _)| t == text)
                .map(|(_, r, _)| r)
                .collect()
        }

        fn combo(&self) -> String {
            self.page.model.button_combo_text(SideButton::Forward)
        }

        fn shortcut_mode(config: &Config) -> Self {
            let mut rig = Self::new(config);
            rig.click("Botão da frente");
            rig.click("Atalho");
            rig
        }
    }

    #[test]
    fn window_to_mouse_switch_only_for_window_switching_combos() {
        const LABEL: &str = "Trazer a janela para o monitor do mouse";
        let mut rig = Rig::shortcut_mode(&Config::default());
        let saved = |rig: &Rig| {
            let mut config = Config::default();
            rig.page.model.apply_config_extras(&mut config);
            config.input.window_to_mouse_monitor
        };
        assert_eq!(rig.combo(), "Alt+Tab");
        assert!(!saved(&rig), "desligado por padrão");
        rig.click(LABEL);
        rig.run(vec![]);
        assert!(saved(&rig));
        assert!(rig.page.has_pending(), "mudança precisa ser salva");
        assert!(rig.page.model.undo());
        assert!(!saved(&rig));

        for combo in ["ctrl+v", "Ctrl+Tab"] {
            rig.page.model.set_button_combo(SideButton::Forward, combo);
            rig.run(vec![]);
            rig.run(vec![]);
            assert!(find_label(&rig.out, LABEL).is_none(), "{combo}");
        }
    }

    #[test]
    fn record_shortcut_captures_combo_and_esc_cancels() {
        use egui::{Key, Modifiers};
        let mut rig = Rig::shortcut_mode(&Config::default());
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT | Modifiers::COMMAND;

        // Sem gravar, apertar teclas não muda o atalho.
        rig.run(tap(Key::P, ctrl_shift));
        assert_eq!(rig.combo(), "Alt+Tab");

        rig.click("Gravar atalho");
        // Só o modificador: continua esperando a tecla.
        rig.run(tap(Key::ControlLeft, Modifiers::CTRL));
        assert_eq!(rig.combo(), "Alt+Tab");
        rig.run(tap(Key::P, ctrl_shift));
        assert_eq!(rig.combo(), "Ctrl+Shift+P");
        // Gravou uma vez só: a próxima combinação não entra.
        rig.run(tap(Key::J, Modifiers::ALT));
        assert_eq!(rig.combo(), "Ctrl+Shift+P");

        rig.click("Gravar atalho");
        rig.run(tap(Key::Escape, Modifiers::NONE));
        rig.run(tap(Key::J, Modifiers::ALT));
        assert_eq!(rig.combo(), "Ctrl+Shift+P", "Esc devia cancelar");

        // Meta não aparece em `Modifiers` no Linux: vem como tecla própria.
        rig.click("Gravar atalho");
        rig.run(vec![key(Key::SuperLeft, true, Modifiers::NONE)]);
        rig.run(tap(Key::E, Modifiers::NONE));
        assert_eq!(rig.combo(), "Meta+E");

        // O egui troca Ctrl+C por `Event::Copy`.
        rig.click("Gravar atalho");
        rig.run(vec![
            egui::Event::ModifiersChanged(Modifiers::CTRL | Modifiers::COMMAND),
            egui::Event::Copy,
        ]);
        assert_eq!(rig.combo(), "Ctrl+C");
    }

    #[test]
    fn record_shortcut_button_change_cancels() {
        let mut rig = Rig::shortcut_mode(&Config::default());
        rig.click("Gravar atalho");
        rig.click("Botão de trás");
        rig.run(tap(egui::Key::J, egui::Modifiers::ALT));
        rig.click("Botão da frente");
        assert_eq!(rig.combo(), "Alt+Tab");
    }

    #[test]
    fn recorded_shortcut_becomes_preset_chip() {
        use egui::{Key, Modifiers};
        let source = "# meu comentário\n";
        let config = Config::from_toml_str(source).unwrap();
        let mut rig = Rig::shortcut_mode(&config);
        assert!(find_label(&rig.out, "Alt+J").is_none());
        rig.click("Gravar atalho");
        rig.run(tap(Key::J, Modifiers::ALT));
        rig.run(vec![]);
        assert!(find_label(&rig.out, "Alt+J").is_some(), "ficha nova");

        // Um preset repetido não vira ficha duplicada.
        rig.click("Gravar atalho");
        rig.run(tap(Key::Tab, Modifiers::ALT));

        let mut saved = config.clone();
        rig.page.apply_theme_preferences(&mut saved);
        assert_eq!(saved.settings.shortcuts, ["Alt+J"]);
        assert!(rig.page.has_pending());
        let text = crate::storage::update_preferences(source, &saved).unwrap();
        assert!(text.contains("# meu comentário"), "{text}");
        let loaded = Config::from_toml_str(&text).unwrap();
        assert_eq!(loaded.settings.shortcuts, ["Alt+J"]);

        // Reaberta a janela, a ficha continua lá e escolhe o atalho.
        let mut rig = Rig::shortcut_mode(&loaded);
        rig.click("Alt+Tab");
        rig.click("Alt+J");
        assert_eq!(rig.combo(), "Alt+J");
    }

    #[test]
    fn item_pad_button_card_shows_the_button_and_removes_it_and_it_survives_saving() {
        let config = Config::default();
        let mut rig = Rig::new(&config);
        rig.page.model.open(2);
        rig.page.select_for_tests(0);
        rig.run(vec![]);
        assert!(!rig.painted("Botão do controle").is_empty());
        assert!(!rig.painted("Gravar botão").is_empty());
        assert!(
            rig.painted("Tirar botão").is_empty(),
            "sem botão, nada a tirar"
        );
        // O botão gravado (aqui, X) aparece com o nome e vai para o arquivo.
        assert!(rig.page.model.set_pad_button(0, Some(0x133)));
        rig.run(vec![]);
        assert!(!rig.painted("X (BTN_NORTH)").is_empty());
        let text =
            crate::storage::update_config("", None, Some(rig.page.menu()), None, None).unwrap();
        let loaded = Config::from_toml_str(&text).unwrap();
        assert_eq!(loaded.menu.items[2].items[0].pad_button, Some(0x133));
        assert!(loaded.validate().is_ok());
        rig.click("Tirar botão");
        assert_eq!(rig.page.menu().items[2].items[0].pad_button, None);
    }

    #[test]
    fn item_key_field_records_single_key_and_saves() {
        use egui::{Key, Modifiers};
        let config = Config::default();
        let mut rig = Rig::new(&config);
        // As três vagas do menu padrão são gavetas: a tecla vai numa ação dentro de "Apps".
        rig.page.model.open(2);
        rig.page.select_for_tests(0);
        rig.run(vec![]);
        assert!(!rig.painted("Tecla no menu").is_empty());
        assert!(
            !rig.painted(
                "Com o menu aberto, aperte esta tecla ou combinação para escolher o item."
            )
            .is_empty()
        );

        rig.click("Gravar tecla");
        // Tab e teclas fora do conjunto não valem; continua gravando.
        rig.run(tap(Key::Backspace, Modifiers::NONE));
        rig.run(tap(Key::Tab, Modifiers::NONE));
        assert_eq!(rig.page.menu().items[2].items[0].key, None);
        rig.run(tap(Key::G, Modifiers::NONE));
        assert_eq!(rig.page.menu().items[2].items[0].key.as_deref(), Some("g"));
        assert!(rig.page.has_pending());

        for (pressed, expected) in [(Key::Num7, "7"), (Key::F12, "F12")] {
            rig.click("Gravar tecla");
            rig.run(tap(pressed, Modifiers::NONE));
            assert_eq!(
                rig.page.menu().items[2].items[0].key.as_deref(),
                Some(expected)
            );
        }
        rig.click("Gravar tecla");
        rig.run(tap(Key::Escape, Modifiers::NONE));
        rig.run(tap(Key::A, Modifiers::NONE));
        assert_eq!(
            rig.page.menu().items[2].items[0].key.as_deref(),
            Some("F12")
        );

        let text =
            crate::storage::update_config("", None, Some(rig.page.menu()), None, None).unwrap();
        let loaded = Config::from_toml_str(&text).unwrap();
        assert_eq!(loaded.menu.items[2].items[0].key.as_deref(), Some("F12"));

        rig.click("Tirar tecla");
        assert_eq!(rig.page.menu().items[2].items[0].key, None);
    }

    #[test]
    fn item_key_recording_cancelled_by_selecting_another_item() {
        let mut rig = Rig::new(&Config::default());
        // As três vagas do menu padrão são gavetas: a tecla vai numa ação dentro de "Apps".
        rig.page.model.open(2);
        rig.page.select_for_tests(0);
        rig.run(vec![]);
        rig.click("Gravar tecla");
        rig.page.select_for_tests(1);
        rig.run(vec![]);
        rig.run(tap(egui::Key::G, egui::Modifiers::NONE));
        assert!(
            rig.page.menu().items[2]
                .items
                .iter()
                .all(|i| i.key.is_none())
        );
    }

    #[test]
    fn ring_badges_sit_outside_the_slot_and_the_other_device_fades() {
        let mut config = Config::default();
        let rig = Rig::new(&config);
        assert!(rig.painted("Q").is_empty());
        config.menu.items[0].key = Some("q".into());
        config.menu.items[0].pad_button = Some(0x134);
        let mut rig = Rig::new(&config);
        let name = format!("{}, gaveta", config.menu.items[0].label);
        let slot = find_node(&rig.out, |n| n.label() == Some(name.as_str()))
            .expect("vaga 1")
            .1;
        // O selo do anel (por cima da vaga), não a letra do desenho do controle.
        let color = |rig: &Rig, text: &str| {
            painted_texts(&rig.out)
                .into_iter()
                .filter(|(t, r, _)| t == text && r.bottom() <= slot.top() + 1.0)
                .min_by(|a, b| {
                    (a.1.center().x - slot.center().x)
                        .abs()
                        .total_cmp(&(b.1.center().x - slot.center().x).abs())
                })
                .unwrap_or_else(|| panic!("sem selo {text}"))
        };
        let (_, key_rect, key_on_mouse) = color(&rig, "Q");
        let (_, pad_rect, pad_on_mouse) = color(&rig, "Y");
        // Vaga 0 (no alto): os selos ficam por cima dela, fora do item.
        for rect in [key_rect, pad_rect] {
            assert!(
                !slot.intersects(rect) && rect.bottom() <= slot.top(),
                "{slot:?} {rect:?}"
            );
        }
        assert!(
            key_rect.center().x < pad_rect.center().x,
            "tecla e depois botão"
        );
        // O do outro aparelho esmaece pela forma (vazado), com o texto opaco e legível.
        let p = window_style::COMANDO;
        let strong_pad = Color32::from_rgb(0xf2, 0xa9, 0x3b);
        let strong_key = Color32::from_rgb(0x1b, 0x20, 0x33);
        assert_eq!(key_on_mouse, strong_key);
        assert_eq!(pad_on_mouse, p.text, "{pad_on_mouse:?}");
        rig.click("Controle");
        let (_, _, key_on_pad) = color(&rig, "Q");
        let (_, _, pad_on_pad) = color(&rig, "Y");
        assert_eq!(key_on_pad, p.text);
        assert_eq!(pad_on_pad, strong_pad);
    }

    #[test]
    fn pad_tab_edits_the_main_menu_with_the_pad_buttons_and_behaviour() {
        let config = Config::from_toml_str(
            "[buttons.back]\ntype = 'radial_menu'\nmenu = 'tras'\n\
             [[menus.tras.items]]\nlabel = 'Rato'\naction = { type = 'keys', combo = 'a' }\n",
        )
        .unwrap();
        let mut rig = Rig::new(&config);
        assert_eq!(rig.page.device(), Device::Mouse);
        assert!(!rig.painted("Rato").is_empty());
        assert!(rig.painted("Comportamento do controle").is_empty());
        rig.click("Controle");
        assert_eq!(rig.page.device(), Device::Pad);
        assert_eq!(
            rig.page.model.active_menu(),
            None,
            "o controle abre o menu principal"
        );
        assert!(rig.painted("Rato").is_empty());
        for text in [
            "Botões do controle",
            "Abrir o menu",
            "Alt+Tab",
            "Modo mouse",
            "Comportamento do controle",
            "Usar o controle",
            "Controle como mouse",
        ] {
            assert!(!rig.painted(text).is_empty(), "sem {text}");
        }
        assert!(find_label(&rig.out, "Trocar botão: Abrir o menu").is_some());
        assert!(find_label(&rig.out, "Controle com os botões em uso destacados: View").is_some());
        // Os ajustes do controle mexem no config da janela.
        rig.click("Manter o menu aberto ao soltar");
        assert!(PAD_CONFIG.with_borrow(|c| c.gamepad.stay_open));
        rig.click("Mouse");
        assert_eq!(rig.page.model.active_menu(), Some("tras"));
        assert!(!rig.painted("Rato").is_empty());
    }

    #[test]
    fn pad_drawing_callouts_select_items_and_rows_focus_their_button() {
        let mut config = Config::default();
        config.menu.items[1].pad_button = Some(0x134);
        let label = config.menu.items[1].label.clone();
        PAD_CONFIG.with_borrow_mut(|c| *c = config.clone());
        let mut rig = Rig::new(&config);
        rig.click("Controle");
        rig.run(vec![]);
        // Uma ficha por botão em uso: o gatilho (View) e o Y do item.
        assert!(find_label(&rig.out, "View · Segurar: abrir o menu").is_some());
        let chip = format!("Y · {label}");
        assert!(
            find_label(&rig.out, &format!("Botão {chip}")).is_some(),
            "Y no desenho"
        );
        rig.click(&chip);
        assert_eq!(rig.page.model.selected(), Some(1));
        // Ponteiro sobre a linha "Abrir o menu": o View fica em foco no desenho.
        let row = find_label(&rig.out, "Trocar botão: Abrir o menu").unwrap();
        rig.run(vec![egui::Event::PointerMoved(Pos2::new(
            row.left() - 120.0,
            row.center().y,
        ))]);
        rig.run(vec![]);
        assert_eq!(rig.page.pad_focus, Some(0x13a));
        rig.run(vec![egui::Event::PointerGone]);
        rig.run(vec![]);
        assert_eq!(rig.page.pad_focus, None);
    }

    /// Clica no rótulo mais alto da tela entre os iguais (o inspetor vem antes do
    /// comportamento do controle, que também tem "Gravar botão").
    fn click_topmost(rig: &mut Rig, label: &str) {
        let tree = rig.out.platform_output.accesskit_update.as_ref().unwrap();
        let rect = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(label))
            .filter_map(|(_, n)| n.bounds())
            .min_by(|a, b| a.y0.total_cmp(&b.y0))
            .map(|b| {
                Rect::from_min_max(
                    Pos2::new(b.x0 as f32, b.y0 as f32),
                    Pos2::new(b.x1 as f32, b.y1 as f32),
                )
            })
            .unwrap_or_else(|| panic!("sem {label}"));
        rig.out = click_at(
            &rig.ctx,
            &mut rig.page,
            &rig.catalog,
            &rig.studio,
            Rig::SIZE,
            rect.center(),
        );
    }

    /// Roda quadros até `done` valer (a thread da gravação entrega o resultado sozinha).
    #[track_caller]
    fn settle(rig: &mut Rig, done: impl Fn(&Rig) -> bool) {
        for _ in 0..100 {
            rig.run(vec![]);
            if done(rig) {
                // Mais um quadro: o resultado pode mudar o leiaute (uma ficha nova no desenho).
                rig.run(vec![]);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("a gravação não terminou");
    }

    fn waiting_for_press(rig: &Rig) -> bool {
        !rig.painted("Aperte agora o botão no controle…").is_empty()
    }

    #[test]
    fn pad_callout_of_an_item_in_any_drawer_opens_it_and_records_its_button() {
        let mut config = Config::default();
        assert!(is_drawer(&config.menu.items[0]));
        config.menu.items[0].items[0].pad_button = Some(0x134);
        config.menu.items[1].pad_button = Some(0x133);
        let inner = config.menu.items[0].items[0].label.clone();
        let root = config.menu.items[1].label.clone();
        PAD_CONFIG.with_borrow_mut(|c| *c = config.clone());
        let mut rig = Rig::new(&config);
        let press = crate::pad_capture::channel_backend(&rig.ctx);
        rig.click("Controle");
        rig.run(vec![]);
        // Ficha de um item dentro da gaveta, vista da raiz.
        rig.click(&format!("Y · {inner}"));
        assert_eq!(rig.page.model.path(), &[0]);
        assert_eq!(rig.page.model.selected(), Some(0));
        rig.run(vec![]);
        assert!(waiting_for_press(&rig), "já grava o botão do item");
        // O X do desenho é de um item da raiz: com a gaveta aberta, volta à raiz.
        rig.click(&format!("Botão X · {root}"));
        assert!(rig.page.model.path().is_empty());
        assert_eq!(rig.page.model.selected(), Some(1));
        rig.run(vec![]);
        assert!(waiting_for_press(&rig));
        press.send(Ok(Some(0x13e))).unwrap();
        press.send(Ok(Some(0x13e))).unwrap();
        settle(&mut rig, |r| {
            r.page.menu().items[1].pad_button == Some(0x13e)
        });
        assert_eq!(rig.page.menu().items[0].items[0].pad_button, Some(0x134));
    }

    #[test]
    fn one_pad_press_records_only_the_last_started_field() {
        let config = Config::default();
        PAD_CONFIG.with_borrow_mut(|c| *c = config.clone());
        let mut rig = Rig::new(&config);
        let press = crate::pad_capture::channel_backend(&rig.ctx);
        rig.click("Controle");
        rig.page.select_for_tests(1);
        rig.run(vec![]);
        click_topmost(&mut rig, "Gravar botão");
        rig.run(vec![]);
        assert!(waiting_for_press(&rig), "item esperando");
        // Trocar o modo mouse cancela a gravação do item.
        rig.click("Trocar botão: Modo mouse");
        rig.run(vec![]);
        // As duas threads leem o mesmo aperto.
        press.send(Ok(Some(0x133))).unwrap();
        press.send(Ok(Some(0x133))).unwrap();
        settle(&mut rig, |_| {
            PAD_CONFIG.with_borrow(|c| c.gamepad.mouse.toggle == Some(0x133))
        });
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            rig.run(vec![]);
        }
        assert_eq!(rig.page.menu().items[1].pad_button, None, "só um campo");
        assert!(rig.page.save_problem().is_none());
    }

    #[test]
    fn pad_mouse_and_switcher_recordings_check_the_menu_being_edited() {
        let mut config = Config::default();
        config.menu.items[2].pad_button = Some(0x134);
        PAD_CONFIG.with_borrow_mut(|c| *c = config.clone());
        let mut rig = Rig::new(&config);
        let press = crate::pad_capture::channel_backend(&rig.ctx);
        rig.click("Controle");
        // X acabou de ser dado a um item (ainda não salvo); Y acabou de ser tirado.
        assert!(rig.page.model.set_pad_button(1, Some(0x133)));
        assert!(rig.page.model.set_pad_button(2, None));
        rig.run(vec![]);
        for row in ["Modo mouse", "Alt+Tab"] {
            rig.click(&format!("Trocar botão: {row}"));
            press.send(Ok(Some(0x133))).unwrap();
            settle(&mut rig, |r| r.painted("Gravando…").is_empty());
            assert_eq!(
                PAD_CONFIG.with_borrow(|c| (c.gamepad.mouse.toggle, c.gamepad.switcher)),
                (None, None),
                "{row}: X já é do item em edição"
            );
        }
        rig.click("Trocar botão: Modo mouse");
        press.send(Ok(Some(0x134))).unwrap();
        settle(&mut rig, |_| {
            PAD_CONFIG.with_borrow(|c| c.gamepad.mouse.toggle == Some(0x134))
        });
        rig.click("Trocar botão: Alt+Tab");
        press.send(Ok(Some(0x2c0))).unwrap();
        settle(&mut rig, |_| {
            PAD_CONFIG.with_borrow(|c| c.gamepad.switcher == Some(0x2c0))
        });
        // E o item não pode pegar o botão do modo mouse.
        rig.page.model.set_pad_toggle(Some(0x134));
        assert!(!rig.page.model.set_pad_button(1, Some(0x134)));
    }

    #[test]
    fn drawer_records_and_removes_its_own_key_and_pad_button() {
        use egui::{Key, Modifiers};
        let config = Config::default();
        PAD_CONFIG.with_borrow_mut(|c| *c = config.clone());
        let mut rig = Rig::new(&config);
        rig.page.select_for_tests(0);
        rig.run(vec![]);
        rig.click("Gravar tecla");
        rig.run(tap(Key::G, Modifiers::NONE));
        rig.run(vec![]);
        assert!(rig.page.menu().items[0].key.is_some(), "tecla da gaveta");
        rig.click("Tirar tecla");
        assert_eq!(rig.page.menu().items[0].key, None);
        let press = crate::pad_capture::channel_backend(&rig.ctx);
        rig.click("Controle");
        rig.page.select_for_tests(0);
        rig.run(vec![]);
        assert!(find_label(&rig.out, "Gravar tecla").is_some());
        click_topmost(&mut rig, "Gravar botão");
        press.send(Ok(Some(0x134))).unwrap();
        settle(&mut rig, |r| {
            r.page.menu().items[0].pad_button == Some(0x134)
        });
        rig.click("Tirar botão");
        assert_eq!(rig.page.menu().items[0].pad_button, None);
    }

    #[test]
    fn generic_pad_buttons_get_a_callout_without_a_drawing_part() {
        let mut config = Config::default();
        assert!(toolbox_core::menu::pad_button_allowed(704));
        config.menu.items[1].pad_button = Some(704);
        let label = config.menu.items[1].label.clone();
        PAD_CONFIG.with_borrow_mut(|c| *c = config.clone());
        let mut rig = Rig::new(&config);
        rig.click("Controle");
        rig.run(vec![]);
        let chip = format!("{} · {label}", crate::pad_section::button_tag(704));
        assert!(find_label(&rig.out, &chip).is_some(), "ficha de {chip}");
        rig.click(&chip);
        assert_eq!(rig.page.model.selected(), Some(1));
    }

    #[test]
    fn drawer_pill_lists_the_shortcuts_inside_and_opens_the_drawer() {
        let mut config = Config::default();
        assert!(is_drawer(&config.menu.items[0]));
        config.menu.items[0].items[0].key = Some("y".into());
        let inner = config.menu.items[0].items[0].label.clone();
        let mut rig = Rig::new(&config);
        assert_eq!(rig.painted("dentro:").len(), 1);
        let label = format!("Atalhos dentro de {}", config.menu.items[0].label);
        let pill = find_label(&rig.out, &label).expect("pílula dentro:");
        let name = format!("{}, gaveta", config.menu.items[0].label);
        let slot = find_node(&rig.out, |n| n.label() == Some(name.as_str()))
            .unwrap()
            .1;
        // Vaga 0: a pílula fica ao lado direito da gaveta, sem cobri-la.
        assert!(
            pill.left() >= slot.right() && pill.top() >= slot.top() - 1.0,
            "{pill:?} {slot:?}"
        );
        rig.click(&label);
        assert_eq!(rig.page.model.path(), &[0]);
        // Dentro da gaveta, o item mostra o próprio selo cheio.
        assert!(rig.painted("dentro:").is_empty());
        let inner_name = rig.page.model.level().iter().position(|i| i.label == inner);
        assert_eq!(inner_name, Some(0));
        assert_eq!(rig.painted("Y").len(), 1);
    }

    #[test]
    fn settings_records_combo_for_item_key() {
        use egui::{Key, Modifiers};
        let config = Config::default();
        let mut rig = Rig::new(&config);
        rig.page.model.open(2);
        rig.page.select_for_tests(0);
        rig.run(vec![]);
        assert!(
            !rig.painted(
                "Com o menu aberto, aperte esta tecla ou combinação para escolher o item."
            )
            .is_empty(),
            "ajuda atualizada deve aparecer no inspetor"
        );

        // Grava Ctrl+Shift+D e confirma normalização, persistência no quadro seguinte e keycap no anel.
        rig.click("Gravar tecla");
        // Tab e Ctrl+Tab são recusados; continua gravando.
        rig.run(tap(Key::Tab, Modifiers::NONE));
        rig.run(tap(Key::Tab, Modifiers::CTRL | Modifiers::COMMAND));
        assert_eq!(rig.page.menu().items[2].items[0].key, None);

        rig.run(tap(
            Key::D,
            Modifiers::CTRL | Modifiers::SHIFT | Modifiers::COMMAND,
        ));
        rig.run(vec![]);
        assert_eq!(
            rig.page.menu().items[2].items[0].key.as_deref(),
            Some("Ctrl+Shift+D")
        );
        assert!(rig.page.has_pending());

        // O selo no anel mostra a combinação completa, por fora da vaga.
        let caps = rig.painted("Ctrl+Shift+D");
        assert_eq!(
            caps.len(),
            2,
            "keycap da combinação deve aparecer no anel e no inspetor"
        );

        // Também grava setas, Space, Enter e Meta+tecla na ordem canônica Ctrl+Alt+Shift+Meta.
        for (events, expected) in [
            (tap(Key::ArrowUp, Modifiers::ALT), "Alt+Up"),
            (
                tap(Key::Space, Modifiers::CTRL | Modifiers::COMMAND),
                "Ctrl+Space",
            ),
            (tap(Key::Enter, Modifiers::SHIFT), "Shift+Enter"),
            (
                vec![
                    egui::Event::Key {
                        key: Key::SuperLeft,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::Key {
                        key: Key::K,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::SHIFT | Modifiers::CTRL | Modifiers::ALT,
                    },
                ],
                "Ctrl+Alt+Shift+Meta+K",
            ),
            (tap(Key::G, Modifiers::NONE), "g"),
        ] {
            rig.click("Gravar tecla");
            rig.run(events);
            assert_eq!(
                rig.page.menu().items[2].items[0].key.as_deref(),
                Some(expected)
            );
        }

        // Esc cancela a gravação sem trocar a tecla já salva.
        rig.click("Gravar tecla");
        rig.run(tap(Key::Escape, Modifiers::NONE));
        rig.run(tap(Key::A, Modifiers::CTRL));
        assert_eq!(rig.page.menu().items[2].items[0].key.as_deref(), Some("g"));

        // Round-trip TOML preserva a combinação gravada.
        rig.click("Gravar tecla");
        rig.run(tap(
            Key::D,
            Modifiers::CTRL | Modifiers::SHIFT | Modifiers::COMMAND,
        ));
        let text =
            crate::storage::update_config("", None, Some(rig.page.menu()), None, None).unwrap();
        let loaded = Config::from_toml_str(&text).unwrap();
        assert_eq!(
            loaded.menu.items[2].items[0].key.as_deref(),
            Some("Ctrl+Shift+D")
        );
    }

    #[test]
    fn keys_mode_presets_and_custom_combo() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let config = Config::default();
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        let ctx = test_ctx();
        let size = Vec2::new(1220.0, 860.0);

        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let out = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let front = find_label(&out, "Botão da frente").expect("Botão da frente");
        let out = click_at(&ctx, &mut page, &catalog, &studio, size, front.center());
        let keys_btn = find_label(&out, "Atalho").expect("modo Atalho");
        let out = click_at(&ctx, &mut page, &catalog, &studio, size, keys_btn.center());

        for preset in menu_model::KEY_PRESETS {
            assert!(
                find_label(&out, preset).is_some(),
                "ficha pronta ausente: {preset}"
            );
        }
        let meta_d = find_label(&out, "Meta+D").expect("ficha Meta+D");
        let out = click_at(&ctx, &mut page, &catalog, &studio, size, meta_d.center());
        assert_eq!(
            *page.model.button_role(SideButton::Forward),
            ButtonRole::Action {
                action: Action::Keys {
                    combo: "Meta+D".into()
                }
            }
        );
        assert!(
            painted_texts(&out)
                .iter()
                .any(|(t, _, _)| t == "Segurar aperta Meta+D")
        );

        // Campo grande de atalho aceita combinação personalizada.
        let field = find_node(&out, |n| {
            n.role() == Role::TextInput && n.label() == Some("Teclas do atalho")
        })
        .expect("campo Teclas do atalho")
        .1;
        click_at(&ctx, &mut page, &catalog, &studio, size, field.center());
        run_page(
            &ctx,
            &mut page,
            &catalog,
            &studio,
            size,
            vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Text("Ctrl+Shift+P".into()),
            ],
        );
        let after = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        assert_eq!(
            *page.model.button_role(SideButton::Forward),
            ButtonRole::Action {
                action: Action::Keys {
                    combo: "Ctrl+Shift+P".into()
                }
            }
        );
        assert!(
            painted_texts(&after)
                .iter()
                .any(|(t, _, _)| t == "Segurar aperta Ctrl+Shift+P")
        );
    }

    #[test]
    fn action_mode_picks_from_list() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let config = Config::default();
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        let ctx = test_ctx();
        let size = Vec2::new(1220.0, 860.0);

        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let out = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let front = find_label(&out, "Botão da frente").expect("Botão da frente");
        let out = click_at(&ctx, &mut page, &catalog, &studio, size, front.center());
        let action_btn = find_label(&out, "Uma ação").expect("modo Uma ação");
        let out = click_at(
            &ctx,
            &mut page,
            &catalog,
            &studio,
            size,
            action_btn.center(),
        );

        assert!(
            painted_texts(&out)
                .iter()
                .any(|(t, _, _)| t.contains("Segurar o botão faz só isso, sem abrir menu")),
            "texto do cartão Uma ação ausente"
        );

        // Filtra por Captura para trazer "Capturar tela" ao topo visível da lista e clica nele.
        let capture_chip = find_label(&out, "Captura").expect("filtro Captura");
        let out = click_at(
            &ctx,
            &mut page,
            &catalog,
            &studio,
            size,
            capture_chip.center(),
        );
        let pick = find_label(&out, "Escolher Capturar tela").expect("Escolher Capturar tela");
        let after = click_at(&ctx, &mut page, &catalog, &studio, size, pick.center());
        assert_eq!(
            *page.model.button_role(SideButton::Forward),
            ButtonRole::Action {
                action: Action::Screenshot {
                    region: false,
                    directory: None,
                }
            },
            "escolher da lista deve gravar ButtonRole::Action"
        );
        assert!(
            painted_texts(&after)
                .iter()
                .any(|(t, _, _)| t == "Segurar faz Capturar tela"),
            "frase do mouse deve refletir a ação escolhida"
        );
        assert!(
            painted_texts(&after)
                .iter()
                .any(|(t, _, _)| t.contains("Segurar o botão faz só isso, sem abrir menu")),
            "cartão Uma ação deve continuar visível após escolher"
        );
        // Persiste no quadro seguinte.
        let next = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        assert!(
            painted_texts(&next)
                .iter()
                .any(|(t, _, _)| t == "Segurar faz Capturar tela")
        );
    }

    #[test]
    fn forward_gets_own_menu() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let config = Config::default();
        let main_before = config.menu.clone();
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        let ctx = test_ctx();
        let size = Vec2::new(1220.0, 860.0);

        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let out = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let front = find_label(&out, "Botão da frente").expect("Botão da frente");
        let out = click_at(&ctx, &mut page, &catalog, &studio, size, front.center());
        let radial_btn = find_label(&out, "Menu radial").expect("modo Menu radial");
        let out = click_at(
            &ctx,
            &mut page,
            &catalog,
            &studio,
            size,
            radial_btn.center(),
        );

        assert_eq!(
            *page.model.button_role(SideButton::Forward),
            ButtonRole::RadialMenu {
                menu: Some("frente".into())
            }
        );
        assert_eq!(page.model.menus().get("frente"), Some(&Menu::default()));
        assert!(
            painted_texts(&out)
                .iter()
                .any(|(t, _, _)| t == "0 de 8 vagas"),
            "menu novo da frente deve começar vazio (0 de 8 vagas)"
        );

        let add_copy = find_label(&out, "Adicionar Copiar").expect("Adicionar Copiar");
        click_at(&ctx, &mut page, &catalog, &studio, size, add_copy.center());
        assert_eq!(page.model.menus()["frente"].items.len(), 1);
        assert_eq!(page.model.menus()["frente"].items[0].label, "Copiar");
        assert_eq!(page.model.menu(), &main_before);
    }

    #[test]
    fn drawer_theme_tag_shown() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let mut config = Config::default();
        let drawer = config
            .menu
            .items
            .iter()
            .position(is_drawer)
            .expect("menu padrão tem gaveta");
        config.menu.items[drawer].theme = Some("pixel".into());
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        page.select_for_tests(drawer);
        let ctx = test_ctx();
        let size = Vec2::new(1220.0, 860.0);

        run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
        let out = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);

        let drawer_label = &config.menu.items[drawer].label;
        let pixel_title = catalog.resolve("pixel").unwrap().title;
        let texts = painted_texts(&out);
        let slot_name = texts
            .iter()
            .find(|(t, r, _)| t == drawer_label && r.left() > 260.0 && r.right() < 900.0)
            .expect("nome da gaveta na vaga radial");
        let tag_text = texts
            .iter()
            .find(|(t, r, _)| {
                t == &pixel_title
                    && r.top() >= slot_name.1.bottom() - 2.0
                    && (r.center().x - slot_name.1.center().x).abs() < 60.0
            })
            .expect("etiqueta com nome do tema (Pixel) abaixo do nome da gaveta");
        let pixel_accent = color(catalog.resolve("pixel").unwrap().palette.accent);
        let shapes = flat_shapes(&out);
        let tag_chip = shapes.iter().find_map(|s| match s {
            egui::Shape::Rect(r)
                if r.fill == pixel_accent && r.rect.contains(tag_text.1.center()) =>
            {
                Some(r.rect)
            }
            _ => None,
        });
        let chip_rect = tag_chip.expect("etiqueta da gaveta deve estar sobre a cor do tema");
        // Ícone de pincel desenhado dentro da etiqueta à esquerda do nome do tema.
        let has_brush = shapes.iter().any(|s| match s {
            egui::Shape::LineSegment { points, .. } => {
                chip_rect.contains(points[0])
                    && chip_rect.contains(points[1])
                    && points[0].x < tag_text.1.left()
            }
            _ => false,
        });
        assert!(
            has_brush,
            "etiqueta da gaveta deve desenhar o ícone de pincel"
        );

        // No inspetor da gaveta: temas em bolinhas + Abrir gaveta + Tirar do menu.
        assert!(find_label(&out, "Abrir gaveta").is_some());
        assert!(find_label(&out, "Tirar do menu").is_some());
        let bauhaus_dot = find_label(&out, "Bauhaus").expect("bolinha do tema Bauhaus");
        let after = click_at(
            &ctx,
            &mut page,
            &catalog,
            &studio,
            size,
            bauhaus_dot.center(),
        );
        assert_eq!(
            page.model.menu().items[drawer].theme.as_deref(),
            Some("bauhaus")
        );
        assert!(
            painted_texts(&after)
                .iter()
                .any(|(t, r, _)| t == "Bauhaus" && r.left() > 260.0 && r.right() < 900.0),
            "etiqueta da gaveta deve atualizar para Bauhaus"
        );
    }

    #[test]
    fn menu_page_light_theme_contrast() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let mut config = Config::default();
        if let Some(drawer) = config.menu.items.iter_mut().find(|i| is_drawer(i)) {
            drawer.theme = Some("pixel".into());
        }
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(&config);
        page.select_for_tests(0);
        let ctx = test_ctx();
        let bege = window_style::BEGE;
        window_style::set_current(&ctx, bege);
        let size = Vec2::new(1220.0, 860.0);

        for mode in menu_model::ButtonMode::ALL {
            page.button = SideButton::Forward;
            page.model.set_button_mode(SideButton::Forward, mode);
            run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
            let output = run_page(&ctx, &mut page, &catalog, &studio, size, vec![]);
            assert!(
                find_label(&output, "Botão da frente").is_some(),
                "mouse anotado deve aparecer no tema claro ({mode:?})"
            );
            let shapes = flat_shapes(&output);
            let texts = painted_texts(&output);
            assert!(!texts.is_empty());
            assert!(
                texts.iter().any(|(t, _, _)| t.starts_with("Segurar ")),
                "frase do botão ausente no tema claro ({mode:?})"
            );
            for (text, rect, ink) in &texts {
                if text.trim().is_empty() {
                    continue;
                }
                let mut bgs = vec![bege.panel, bege.surface, bege.surface_2, bege.accent];
                for shape in &shapes {
                    if let egui::Shape::Rect(r) = shape
                        && r.fill.a() == 255
                        && r.rect.contains(rect.center())
                    {
                        bgs.push(r.fill);
                    }
                }
                let best = bgs
                    .into_iter()
                    .map(|bg| contrast(*ink, bg))
                    .fold(0.0_f32, f32::max);
                assert!(
                    best >= 4.5,
                    "contraste insuficiente no Bege ({mode:?}) para \"{text}\" ({ink:?}, melhor={best:.2})"
                );
            }
        }
        // Em 900 px com tema claro, todos os modos empilham sem cortar nenhum controle.
        for mode in menu_model::ButtonMode::ALL {
            page.button = SideButton::Forward;
            page.model.set_button_mode(SideButton::Forward, mode);
            let narrow = Vec2::new(900.0, 2200.0);
            run_page(&ctx, &mut page, &catalog, &studio, narrow, vec![]);
            let output = run_page(&ctx, &mut page, &catalog, &studio, narrow, vec![]);
            if let Some(tree) = &output.platform_output.accesskit_update {
                for (_, node) in &tree.nodes {
                    if let Some(b) = node.bounds()
                        && b.x1 > b.x0
                    {
                        assert!(
                            b.x1 as f32 <= narrow.x + 2.0,
                            "controle {:?} estoura 900 px ({mode:?}): {b:?}",
                            node.label()
                        );
                    }
                }
            }
        }
        window_style::set_current(&ctx, window_style::COMANDO);
    }

    // ---- Tempo de segurar ----

    const WIDE: Vec2 = Vec2::new(1220.0, 1100.0);

    fn long_press_page(config: &Config) -> MenuPage {
        let mut page = MenuPage::new(config.menu.clone(), DictationMode::Plain, true);
        page.load_theme_preferences(config);
        page
    }

    fn long_press_of(page: &MenuPage) -> u32 {
        let mut config = Config::default();
        page.apply_theme_preferences(&mut config);
        config.input.long_press_ms
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn ctrl_z() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }
    }

    #[test]
    fn long_press_drag_is_one_undo_step_and_ctrl_z_restores_it() {
        let mut config = Config::default();
        config.input.long_press_ms = 250;
        let mut page = long_press_page(&config);
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let ctx = test_ctx();
        let run =
            |page: &mut MenuPage, events| run_page(&ctx, page, &catalog, &studio, WIDE, events);
        run(&mut page, vec![]);
        let output = run(&mut page, vec![]);
        let slider = find_label(&output, "Tempo para abrir").expect("slider");
        let at = |t: f32| Pos2::new(slider.left() + t * slider.width(), slider.center().y);
        run(&mut page, vec![egui::Event::PointerMoved(at(0.2))]);
        run(&mut page, vec![button(at(0.2), true)]);
        for t in [0.4, 0.6, 0.8] {
            run(&mut page, vec![egui::Event::PointerMoved(at(t))]);
        }
        run(&mut page, vec![button(at(0.8), false)]);
        run(&mut page, vec![]);
        assert!(long_press_of(&page) > 900);
        assert!(page.has_pending());
        assert_eq!(page.model.changes(), 1);
        run(&mut page, vec![ctrl_z()]);
        run(&mut page, vec![]);
        assert_eq!(long_press_of(&page), 250);
        assert!(!page.has_pending());
        assert!(!page.model.can_undo());
    }

    #[test]
    fn ctrl_z_waits_while_the_removal_dialog_is_open() {
        let mut page = long_press_page(&Config::default());
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let ctx = test_ctx();
        let run =
            |page: &mut MenuPage, events| run_page(&ctx, page, &catalog, &studio, WIDE, events);
        page.model.set_long_press_ms(900);
        page.model.end_long_press();
        let drawer = page
            .model
            .level()
            .iter()
            .position(is_drawer)
            .expect("gaveta");
        assert!(matches!(
            page.model.request_removal(drawer),
            Removal::NeedsConfirmation { .. }
        ));
        run(&mut page, vec![]);
        run(&mut page, vec![]);
        run(&mut page, vec![ctrl_z()]);
        assert_eq!(long_press_of(&page), 900);
        assert!(page.model.pending_removal().is_some());
    }

    #[test]
    fn ready_drawer_notice_uses_its_name() {
        for (entry, name) in [
            ("Mídia", "Mídia"),
            ("Colar como…", "Colar como"),
            (menu_model::NEW_DRAWER_NAME, menu_model::NEW_DRAWER_NAME),
        ] {
            let mut config = Config::default();
            config.menu.items.truncate(1);
            let mut page = long_press_page(&config);
            page.category = Some(Category::Drawers);
            let catalog = toolbox_radial::builtin_catalog();
            let studio = StudioConfig::default();
            let ctx = test_ctx();
            run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![]);
            let output = run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![]);
            let row = find_label(&output, &format!("Adicionar {entry}")).expect(entry);
            click_at(&ctx, &mut page, &catalog, &studio, WIDE, row.center());
            assert_eq!(page.notice, format!("\"{name}\" entrou na vaga 2."));
        }
    }

    #[test]
    fn long_press_slider_writes_input_and_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("toolbox-long-press-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# topo\n[input] # entrada\n# quanto segurar\nlong_press_ms = 250 # ms\n",
        )
        .unwrap();
        let mut app = crate::test_settings(path.clone()).unwrap();
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let ctx = test_ctx();
        run_page(&ctx, &mut app.menu_page, &catalog, &studio, WIDE, vec![]);
        let output = run_page(&ctx, &mut app.menu_page, &catalog, &studio, WIDE, vec![]);
        let slider = find_label(&output, "Tempo para abrir").expect("slider");
        assert!(!app.has_pending());
        click_at(
            &ctx,
            &mut app.menu_page,
            &catalog,
            &studio,
            WIDE,
            Pos2::new(slider.right() - 1.0, slider.center().y),
        );
        run_page(&ctx, &mut app.menu_page, &catalog, &studio, WIDE, vec![]);
        let chosen = long_press_of(&app.menu_page);
        assert!(chosen > 1400, "fim do trilho: {chosen}");
        assert_eq!(app.pending_count(), 1);
        assert!(app.section_pending(crate::Section::Menu));
        app.save_all();
        let saved = std::fs::read_to_string(&path).unwrap();
        for comment in ["# topo", "# entrada", "# quanto segurar", "# ms"] {
            assert!(saved.contains(comment), "{comment}: {saved}");
        }
        assert_eq!(
            Config::from_toml_str(&saved).unwrap().input.long_press_ms,
            chosen
        );
        assert!(!app.has_pending(), "{}", app.status);
        assert!(!app.section_pending(crate::Section::Menu));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn long_press_clamped_to_range_with_notice() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let mut page = long_press_page(&Config::default());
        let ctx = test_ctx();
        run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![]);
        for (typed, expected, notice) in
            [("50", 120, true), ("5000", 1500, true), ("600", 600, false)]
        {
            let output = run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![]);
            let field = find_label(&output, "Tempo para abrir em ms").expect("campo");
            click_at(&ctx, &mut page, &catalog, &studio, WIDE, field.center());
            let select_all = egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            };
            run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![select_all]);
            // Uma tecla por quadro, como quem digita.
            for ch in typed.chars() {
                let key = vec![egui::Event::Text(ch.to_string())];
                run_page(&ctx, &mut page, &catalog, &studio, WIDE, key);
                assert!((120..=1500).contains(&long_press_of(&page)));
            }
            // Sai do campo.
            click_at(
                &ctx,
                &mut page,
                &catalog,
                &studio,
                WIDE,
                Pos2::new(1.0, 1.0),
            );
            let output = run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![]);
            assert_eq!(long_press_of(&page), expected, "digitado {typed}");
            let texts = painted_texts(&output);
            assert_eq!(
                texts
                    .iter()
                    .any(|(t, _, _)| t.starts_with("Use de 120 a 1500 ms")),
                notice,
                "digitado {typed}"
            );
            assert!(
                texts.iter().any(|(t, _, _)| t == &expected.to_string()),
                "o campo mostra o valor valendo ({expected})"
            );
            let mut config = Config::default();
            page.apply_theme_preferences(&mut config);
            let text = toml::to_string(&config).unwrap();
            assert!(Config::from_toml_str(&text).is_ok());
        }
    }

    #[test]
    fn long_press_help_text_by_range() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        for (ms, help) in [
            (120, "Rápido: abre quase na hora"),
            (199, "Rápido: abre quase na hora"),
            (200, "Normal"),
            (400, "Normal"),
            (401, "Calmo: evita abrir sem querer"),
        ] {
            let mut config = Config::default();
            config.input.long_press_ms = ms;
            let mut page = long_press_page(&config);
            let ctx = test_ctx();
            run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![]);
            let output = run_page(&ctx, &mut page, &catalog, &studio, WIDE, vec![]);
            assert!(
                painted_texts(&output).iter().any(|(t, _, _)| t == help),
                "{ms}: {help}"
            );
        }
    }

    #[test]
    fn long_press_test_area_fills_only_while_held() {
        let catalog = toolbox_radial::builtin_catalog();
        let studio = StudioConfig::default();
        let mut config = Config::default();
        config.input.long_press_ms = 1000;
        let mut page = long_press_page(&config);
        let ctx = test_ctx();
        let mut time = 0.0;
        let mut frame = |page: &mut MenuPage, dt: f64, events: Vec<egui::Event>| {
            time += dt;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, WIDE)),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| page.ui(ui, &catalog, "toolbox", &studio, &mut Config::default()),
            );
            output.textures_delta.clear();
            output
        };
        let button = |pos: Pos2, pressed: bool| {
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        frame(&mut page, 0.1, vec![]);
        let output = frame(&mut page, 0.1, vec![]);
        let test = find_label(&output, "Testar")
            .expect("botão Testar")
            .center();
        frame(&mut page, 0.1, vec![egui::Event::PointerMoved(test)]);
        frame(&mut page, 0.1, button(test, true));
        frame(&mut page, 0.1, button(test, false));
        let output = frame(&mut page, 0.5, vec![]);
        let area = find_label(&output, "Área de teste: segure o clique").expect("área");
        assert!((area.width() - 120.0).abs() < 1.0 && (area.height() - 80.0).abs() < 1.0);
        let accent = window_style::COMANDO.accent;
        let filled = |output: &egui::FullOutput| {
            flat_shapes(output)
                .into_iter()
                .filter_map(|s| match s {
                    egui::Shape::Rect(r) if r.fill == accent && area.contains_rect(r.rect) => {
                        Some(r.rect.width())
                    }
                    _ => None,
                })
                .fold(0.0_f32, f32::max)
        };
        let delay = |output: &egui::FullOutput| {
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        assert_eq!(filled(&output), 0.0);

        let pos = area.center();
        frame(&mut page, 0.1, vec![egui::Event::PointerMoved(pos)]);
        frame(&mut page, 0.1, button(pos, true));
        let quarter = frame(&mut page, 0.25, vec![]);
        assert!(
            (filled(&quarter) - 30.0).abs() < 4.0,
            "{}",
            filled(&quarter)
        );
        assert_eq!(delay(&quarter), std::time::Duration::ZERO);
        let half = frame(&mut page, 0.25, vec![]);
        assert!((filled(&half) - 60.0).abs() < 4.0, "{}", filled(&half));
        frame(&mut page, 1.0, vec![]);
        let mut full = frame(&mut page, 1.0, vec![]);
        for _ in 0..3 {
            full = frame(&mut page, 0.5, vec![]);
        }
        assert!((filled(&full) - 120.0).abs() < 1.0);
        assert_ne!(
            delay(&full),
            std::time::Duration::ZERO,
            "cheia, não repinta"
        );

        frame(&mut page, 0.1, button(pos, false));
        let mut released = frame(&mut page, 0.5, vec![]);
        for _ in 0..5 {
            released = frame(&mut page, 0.5, vec![]);
        }
        assert_eq!(filled(&released), 0.0);
        assert_ne!(delay(&released), std::time::Duration::ZERO);
        assert_eq!(long_press_of(&page), 1000, "testar não muda o valor");
    }

    // Leva 3b, Task 12: bloco "Seletor de janelas" na página Menu, clique real e persistência.
    #[test]
    fn thumbnail_style_can_be_clicked_and_survives_save() {
        let source = "# comentário preservado\n";
        let mut saved = Config::from_toml_str(source).unwrap();
        let mut rig = Rig::shortcut_mode(&saved);
        assert!(rig.painted("Miniaturas").is_empty());
        rig.click("Radial do ToolBox");
        rig.run(vec![]);
        assert!(!rig.painted("Apps e janelas").is_empty());
        rig.click("Miniaturas");
        rig.run(vec![]);
        rig.page.apply_theme_preferences(&mut saved);
        let text = crate::storage::update_preferences(source, &saved).unwrap();
        let reloaded = Config::from_toml_str(&text).unwrap();
        assert_eq!(
            reloaded
                .buttons
                .window_switcher_for(SideButton::Forward)
                .id(),
            "radial_thumbnails"
        );
        // Voltar para Padrão do KDE esconde os estilos; escolher Radial de novo abre o padrão.
        rig.click("Padrão do KDE");
        rig.run(vec![]);
        assert!(rig.painted("Miniaturas").is_empty());
        rig.click("Radial do ToolBox");
        rig.run(vec![]);
        rig.page.apply_theme_preferences(&mut saved);
        assert_eq!(
            saved.buttons.window_switcher_for(SideButton::Forward).id(),
            "radial"
        );
    }

    #[test]
    fn win_switcher_block_clicks_persists_and_hides_for_non_window_combos() {
        use toolbox_core::WindowSwitcher;

        let source = "# comentário preservado\n";
        let config = Config::from_toml_str(source).unwrap();
        let mut rig = Rig::shortcut_mode(&config);

        // Com Alt+Tab (padrão do modo Atalho), o bloco aparece com Padrão do KDE selecionado.
        assert!(!rig.painted("Seletor de janelas").is_empty());
        assert!(find_label(&rig.out, "Padrão do KDE").is_some());
        assert!(find_label(&rig.out, "Radial do ToolBox").is_some());
        assert_eq!(
            rig.page.model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );

        // Clique real em "Radial do ToolBox" atualiza o modelo e persiste no quadro seguinte.
        rig.click("Radial do ToolBox");
        rig.run(vec![]);
        assert_eq!(
            rig.page.model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Radial
        );
        assert!(rig.page.has_pending());

        // Salvar no TOML preserva comentários e recarrega o modo Radial.
        let mut saved = config.clone();
        rig.page.apply_theme_preferences(&mut saved);
        let text = crate::storage::update_preferences(source, &saved).unwrap();
        assert!(text.contains("# comentário preservado"), "{text}");
        assert!(text.contains("window_switcher = \"radial\""), "{text}");
        let reloaded = Config::from_toml_str(&text).unwrap();
        assert_eq!(
            reloaded.buttons.window_switcher_for(SideButton::Forward),
            WindowSwitcher::Radial
        );

        // Trocar para Meta+D esconde o bloco e volta para Padrão do KDE.
        rig.click("Meta+D");
        rig.run(vec![]);
        assert!(rig.painted("Seletor de janelas").is_empty());
        assert_eq!(
            rig.page.model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );

        // Ctrl+Tab (troca de aba) também esconde o bloco e reseta para KDE.
        rig.page
            .model
            .set_button_combo(SideButton::Forward, "Ctrl+Tab");
        rig.run(vec![]);
        assert!(rig.painted("Seletor de janelas").is_empty());
        assert_eq!(
            rig.page.model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );

        // Trocar para Meta+Tab mostra o bloco de novo.
        rig.click("Meta+Tab");
        rig.run(vec![]);
        assert!(!rig.painted("Seletor de janelas").is_empty());

        // Voltar para Padrão do KDE remove a chave `window_switcher` do TOML ao salvar.
        rig.click("Radial do ToolBox");
        rig.run(vec![]);
        rig.click("Padrão do KDE");
        rig.run(vec![]);
        assert_eq!(
            rig.page.model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );
        let mut back_to_kde = reloaded.clone();
        rig.page.apply_theme_preferences(&mut back_to_kde);
        let cleaned = crate::storage::update_preferences(&text, &back_to_kde).unwrap();
        assert!(!cleaned.contains("window_switcher"), "{cleaned}");

        // Tela estreita (<= 920 px): o bloco continua visível e clicável.
        let narrow = Vec2::new(880.0, 1400.0);
        rig.out = run_page(
            &rig.ctx,
            &mut rig.page,
            &rig.catalog,
            &rig.studio,
            narrow,
            vec![],
        );
        assert!(!rig.painted("Seletor de janelas").is_empty());
        let target =
            find_label(&rig.out, "Radial do ToolBox").expect("Radial do ToolBox na tela estreita");
        let pos = target.center();
        for ev in [
            vec![egui::Event::PointerMoved(pos)],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![],
        ] {
            rig.out = run_page(
                &rig.ctx,
                &mut rig.page,
                &rig.catalog,
                &rig.studio,
                narrow,
                ev,
            );
        }
        assert_eq!(
            rig.page.model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Radial
        );
    }
}
