//! Cartão "Controle como mouse" da aba Controle (página Menu): botão que liga e desliga o modo,
//! velocidades do ponteiro e da rolagem, ligar sozinho nas ferramentas e a tabela
//! "Botões no modo mouse".
//!
//! A gravação do botão lê o controle só para leitura e só enquanto espera (no máximo
//! [`crate::pad_capture::RECORD_TIMEOUT`]); nenhum botão apertado vai para o log.

use crate::apps_list::{self, AppEntry, AppsSection};
use crate::icon_cache::IconCache;
use crate::menu_model::{self, CatalogEntry, Category, EntryKind, fold};
use crate::menu_page::widgets_menu;
use crate::pad_section::button_name;
use crate::{widgets, widgets_shell, window_style};
use eframe::egui;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use toolbox_core::config::{PadMouseBinding, PadMouseConfig};
use toolbox_core::pad_mouse::{BTN_EAST, BTN_SOUTH, BTN_TL2, BTN_TR2};
use toolbox_core::{Action, Config, DictationMode};

const POINTER_SPEED: std::ops::RangeInclusive<f32> = 200.0..=4000.0;
const SCROLL_SPEED: std::ops::RangeInclusive<f32> = 0.25..=4.0;

/// O que um botão faz no modo mouse, na linguagem da tabela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Key,
    Action,
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Recording {
    Idle,
    Waiting,
    Got(u16),
    Failed(String),
}

/// Por que o botão não pode ligar e desligar o modo (`None` = serve). Recusa o gatilho, A, B,
/// os gatilhos de clique e qualquer botão que já escolhe um item de algum menu.
pub fn toggle_refusal(config: &Config, code: u16) -> Option<String> {
    let trigger = config.gamepad.trigger;
    if code == trigger {
        return Some("Esse é o botão que abre o menu. Escolha outro.".into());
    }
    if matches!(code, BTN_SOUTH | BTN_EAST) {
        return Some("A e B são Enter e Esc no modo mouse. Escolha outro botão.".into());
    }
    if matches!(code, BTN_TL2 | BTN_TR2) {
        return Some("Os gatilhos (LT e RT) são os cliques do mouse. Escolha outro botão.".into());
    }
    if config.gamepad.switcher == Some(code) {
        return Some("Esse botão abre o Alt+Tab do controle. Escolha outro.".into());
    }
    crate::pad_section::item_refusal(config, code)
}

/// Define o botão liga/desliga (ele não aceita ação, então sai da tabela de substituições).
pub fn set_toggle(config: &mut Config, code: Option<u16>) {
    config.gamepad.mouse.toggle = code;
    if let Some(code) = code {
        config.gamepad.mouse.buttons.remove(&code);
    }
}

/// Acrescenta um botão à tabela (começa em "Nada"). `Err` com o motivo da recusa.
pub fn add_button(config: &mut Config, code: u16) -> Result<(), String> {
    if matches!(code, BTN_TL2 | BTN_TR2) {
        return Err("Os gatilhos (LT e RT) são os cliques do mouse.".into());
    }
    if config.gamepad.mouse.toggle == Some(code) {
        return Err("Esse botão liga e desliga o modo mouse.".into());
    }
    if config.gamepad.switcher == Some(code) {
        return Err("Esse botão abre o Alt+Tab do controle.".into());
    }
    if config.gamepad.mouse.bindings().contains_key(&code) {
        return Err("Esse botão já está na tabela.".into());
    }
    config
        .gamepad
        .mouse
        .buttons
        .insert(code, PadMouseBinding::Nothing);
    Ok(())
}

/// Grava a tecla digitada: não aceita vazio nem combinação que o teclado virtual não entende.
pub fn commit_combo(mouse: &mut PadMouseConfig, code: u16, text: &str) -> Result<(), String> {
    let combo = text.trim().to_lowercase();
    if combo.is_empty() {
        return Err("A tecla não pode ficar vazia.".into());
    }
    if toolbox_linux::keyboard::parse_combo(&combo).is_err() {
        return Err(format!(
            "Não entendi «{combo}». Use nomes como enter, esc, up ou ctrl+c."
        ));
    }
    set_binding(mouse, code, PadMouseBinding::Key { combo });
    Ok(())
}

/// Os botões que a tabela mostra: os do padrão mais os que a pessoa acrescentou, sem o botão
/// de liga/desliga (ele não aceita ação).
pub fn table_buttons(mouse: &PadMouseConfig) -> Vec<u16> {
    mouse.bindings().into_keys().collect()
}

pub fn kind_of(binding: &PadMouseBinding) -> Kind {
    match binding {
        PadMouseBinding::Key { .. } => Kind::Key,
        PadMouseBinding::Action { .. } => Kind::Action,
        PadMouseBinding::Nothing => Kind::Nothing,
    }
}

/// Grava a escolha de um botão; se for igual ao padrão, tira a substituição para a
/// configuração ficar enxuta.
pub fn set_binding(mouse: &mut PadMouseConfig, code: u16, binding: PadMouseBinding) {
    if PadMouseConfig::default_bindings().get(&code) == Some(&binding) {
        mouse.buttons.remove(&code);
    } else {
        mouse.buttons.insert(code, binding);
    }
}

/// Troca o tipo do botão, aproveitando o que já havia quando faz sentido.
pub fn set_kind(mouse: &mut PadMouseConfig, code: u16, kind: Kind, actions: &[Action]) {
    let current = mouse.bindings().get(&code).cloned();
    let next = match (kind, current) {
        (Kind::Key, Some(b @ PadMouseBinding::Key { .. })) => b,
        (Kind::Key, _) => PadMouseBinding::Key {
            combo: "enter".into(),
        },
        (Kind::Action, Some(b @ PadMouseBinding::Action { .. })) => b,
        (Kind::Action, _) => PadMouseBinding::Action {
            action: actions.first().cloned().unwrap_or(Action::Repeat),
        },
        (Kind::Nothing, _) => PadMouseBinding::Nothing,
    };
    set_binding(mouse, code, next);
}

/// "Restaurar padrão": apaga todas as substituições.
pub fn restore_defaults(mouse: &mut PadMouseConfig) {
    mouse.buttons.clear();
}

pub fn set_pointer_speed(mouse: &mut PadMouseConfig, value: f32) {
    if value.is_finite() {
        mouse.pointer_speed = value
            .clamp(*POINTER_SPEED.start(), *POINTER_SPEED.end())
            .round() as u32;
    }
}

pub fn set_scroll_speed(mouse: &mut PadMouseConfig, value: f32) {
    if value.is_finite() {
        // Passos de 0,05: o chip mostra duas casas e o arquivo fica legível.
        mouse.scroll_speed =
            ((value.clamp(*SCROLL_SPEED.start(), *SCROLL_SPEED.end())) * 20.0).round() / 20.0;
    }
}

/// Uma ação que a tabela oferece, com a categoria do catálogo (a busca também a usa).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOption {
    pub name: String,
    pub category: Category,
    pub action: Action,
    pub phrase: String,
    pub example: String,
    /// A entrada genérica "Abrir aplicativo": abre a lista de apps em vez de gravar a ação.
    pub picker: bool,
}

/// Ações que a tabela oferece: as do catálogo do editor do menu, sem repetir.
pub fn action_options() -> Vec<ActionOption> {
    let entries: Vec<CatalogEntry> = menu_model::catalog(DictationMode::Plain);
    let mut out: Vec<ActionOption> = Vec::new();
    for entry in entries {
        if let EntryKind::Action(action) = entry.kind.clone()
            && !out.iter().any(|o| o.action == action)
        {
            out.push(ActionOption {
                name: entry.item_name().to_owned(),
                category: entry.category,
                picker: entry.is_app_picker(),
                phrase: entry.phrase,
                example: entry.example,
                action,
            });
        }
    }
    out
}

/// Opções que o predicado de busca do catálogo do editor do menu aceita (nome, frase, exemplo
/// e categoria; sem diferenciar maiúsculas nem acentos).
pub fn filter_options<'a>(options: &'a [ActionOption], query: &str) -> Vec<&'a ActionOption> {
    let query = fold(query.trim());
    options
        .iter()
        .filter(|o| menu_model::text_matches(&query, &o.name, &o.phrase, &o.example, o.category))
        .collect()
}

/// Se a opção aparece marcada para a ação atual do botão. Um `Launch` concreto do catálogo
/// compara o argv inteiro; a entrada genérica marca qualquer `Launch` que o catálogo não tem.
pub fn option_selected(
    option: &ActionOption,
    current: Option<&PadMouseBinding>,
    options: &[ActionOption],
) -> bool {
    let Some(PadMouseBinding::Action { action }) = current else {
        return false;
    };
    if option.picker {
        return is_launch(action)
            && !options
                .iter()
                .any(|o| !o.picker && is_launch(&o.action) && &o.action == action);
    }
    &option.action == action
}

/// O seletor aberto só vale enquanto a linha existe e continua sendo "Ação do menu".
pub fn picker_valid(mouse: &PadMouseConfig, code: u16) -> bool {
    matches!(
        mouse.bindings().get(&code),
        Some(PadMouseBinding::Action { .. })
    )
}

/// Nome do app de um `Launch`: o do catálogo quando o argv inteiro bate; senão o programa e,
/// para lançadores genéricos (`flatpak run org.x.Y`), o alvo, que é a parte distintiva.
pub fn launch_label(command: &[String], options: &[ActionOption]) -> String {
    if let Some(o) = options
        .iter()
        .find(|o| !o.picker && matches!(&o.action, Action::Launch { command: c } if c == command))
    {
        return o.name.clone();
    }
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).to_owned();
    let program = command.first().map(|p| base(p)).unwrap_or_default();
    if matches!(program.as_str(), "flatpak" | "snap" | "env" | "gtk-launch")
        && let Some(target) = command
            .iter()
            .skip(1)
            .find(|a| !a.starts_with('-') && !matches!(a.as_str(), "run" | "launch"))
    {
        return format!("{program} {}", base(target));
    }
    program
}

/// Corta o texto em `max` caracteres, com reticências (o texto inteiro vai no tooltip).
pub fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// A ação de abrir app: qualquer `Launch`.
pub fn is_launch(action: &Action) -> bool {
    matches!(action, Action::Launch { .. })
}

/// Grava o app escolhido como o `Launch` do botão.
pub fn set_launch(mouse: &mut PadMouseConfig, code: u16, app: &AppEntry) {
    set_binding(
        mouse,
        code,
        PadMouseBinding::Action {
            action: Action::Launch {
                command: app.command.clone(),
            },
        },
    );
}

/// Estado da escolha aberta (só um botão por vez). Fica na thread da interface porque o cache
/// de ícones não atravessa threads.
struct Picker {
    code: Option<u16>,
    query: String,
    /// "Abrir aplicativo" escolhido: mostra a lista de apps embaixo.
    launch: bool,
    apps: AppsSection,
    icons: IconCache,
}

thread_local! {
    static PICKER: RefCell<Picker> = RefCell::new(Picker {
        code: None,
        query: String::new(),
        launch: false,
        apps: AppsSection::default(),
        icons: IconCache::new(),
    });
}

/// Fecha o seletor se ele é o desta linha.
fn close_picker(code: u16) {
    PICKER.with_borrow_mut(|p| {
        if p.code == Some(code) {
            p.close();
        }
    });
}

impl Picker {
    fn open(&mut self, code: u16, launch: bool) {
        self.close();
        self.code = Some(code);
        self.launch = launch;
        if launch {
            self.apps.open();
        }
    }

    fn close(&mut self) {
        self.code = None;
        self.query.clear();
        self.launch = false;
        self.apps.close();
    }
}

/// O painel de escolha embaixo da linha: busca de ação e, para "Abrir aplicativo", a lista de
/// apps com ícone e busca própria.
fn action_picker(
    ui: &mut egui::Ui,
    mouse: &mut PadMouseConfig,
    code: u16,
    options: &[ActionOption],
) {
    PICKER.with_borrow_mut(|picker| {
        if picker.code != Some(code) {
            return;
        }
        // A linha pode ter sumido ou mudado de tipo desde que o painel abriu.
        if !picker_valid(mouse, code) {
            picker.close();
            return;
        }
        let p = window_style::current();
        let mut chosen: Option<ActionOption> = None;
        egui::Frame::new()
            .fill(p.surface)
            .corner_radius(p.radius)
            .inner_margin(8)
            .show(ui, |ui| {
                widgets::search_field(ui, &mut picker.query, "Buscar ação");
                let found = filter_options(options, &picker.query);
                egui::ScrollArea::vertical()
                    .id_salt(("pad-mouse-actions", code))
                    .max_height(220.0)
                    .show(ui, |ui| {
                        if found.is_empty() {
                            ui.label(
                                egui::RichText::new("Nada encontrado")
                                    .size(12.5)
                                    .color(p.muted),
                            );
                        }
                        let current = mouse.bindings().get(&code).cloned();
                        for option in found {
                            let selected = option_selected(option, current.as_ref(), options);
                            let text = format!("{}  ·  {}", option.name, option.category.label());
                            if ui.selectable_label(selected, text).clicked() {
                                chosen = Some(option.clone());
                            }
                        }
                    });
            });
        if let Some(option) = chosen {
            if option.picker {
                if !picker.launch {
                    picker.launch = true;
                    picker.apps.open();
                }
            } else {
                set_binding(
                    mouse,
                    code,
                    PadMouseBinding::Action {
                        action: option.action,
                    },
                );
                picker.close();
                return;
            }
        }
        if picker.launch {
            ui.add_space(4.0);
            let mut picked = None;
            egui::Frame::new()
                .fill(p.surface)
                .corner_radius(p.radius)
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new("Qual app abrir?")
                            .size(12.5)
                            .color(p.muted),
                    );
                    widgets::search_field(ui, &mut picker.apps.query, "Buscar app");
                    let tint = widgets_menu::category_color(Category::Apps, p);
                    egui::ScrollArea::vertical()
                        .id_salt(("pad-mouse-apps", code))
                        .max_height(260.0)
                        .show(ui, |ui| {
                            let Picker { apps, icons, .. } = &mut *picker;
                            picked = apps_list::apps_panel(ui, apps, icons, tint, false, true);
                        });
                });
            if let Some(app) = picked {
                set_launch(mouse, code, &app);
                picker.close();
            }
        }
    });
}

fn kind_options() -> [(Kind, &'static str); 3] {
    [
        (Kind::Key, "Tecla"),
        (Kind::Action, "Ação do menu"),
        (Kind::Nothing, "Nada"),
    ]
}

fn speed_chip(value: f32) -> String {
    format!("{value:.0} px/s")
}

fn scroll_chip(value: f32) -> String {
    format!("{value:.2}×").replace('.', ",")
}

/// Nome do botão sem o código entre parênteses ("A", "LB", "D-pad ↑").
fn short_name(code: u16) -> String {
    match code {
        0x220 => "D-pad ↑".into(),
        0x221 => "D-pad ↓".into(),
        0x222 => "D-pad ←".into(),
        0x223 => "D-pad →".into(),
        _ => button_name(code)
            .split(" (")
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

/// Estado da gravação do botão liga/desliga, global na janela: a lista "Botões do controle"
/// da página Menu e a linha completa daqui esperam o mesmo aperto.
fn toggle_state(ctx: &egui::Context) -> Arc<Mutex<Recording>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with(
            egui::Id::unique("toolbox-pad-mouse-toggle-recording"),
            || Arc::new(Mutex::new(Recording::Idle)),
        )
        .clone()
    })
}

/// Começa a gravar o botão que liga e desliga o modo mouse (só leitura, sem grab).
pub fn start_toggle_recording(ctx: &egui::Context) {
    start_recording(ctx, toggle_state(ctx), crate::pad_capture::CaptureKind::Any);
}

/// Espera o botão em `shared`; começar cancela qualquer outra gravação do controle da janela.
fn start_recording(
    ctx: &egui::Context,
    shared: Arc<Mutex<Recording>>,
    kind: crate::pad_capture::CaptureKind,
) {
    {
        let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
        if *state == Recording::Waiting {
            return;
        }
        *state = Recording::Waiting;
    }
    let cancelled = shared.clone();
    crate::pad_capture::start(
        ctx,
        kind,
        move || {
            let mut state = cancelled.lock().unwrap_or_else(PoisonError::into_inner);
            if *state == Recording::Waiting {
                *state = Recording::Idle;
            }
        },
        move |result| {
            *shared.lock().unwrap_or_else(PoisonError::into_inner) =
                match crate::pad_capture::outcome(result) {
                    Ok(code) => Recording::Got(code),
                    Err(why) => Recording::Failed(why),
                };
        },
    );
}

pub fn toggle_waiting(ctx: &egui::Context) -> bool {
    *toggle_state(ctx)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        == Recording::Waiting
}

/// O cartão inteiro.
pub fn pad_mouse_section(ui: &mut egui::Ui, config: &mut Config) {
    widgets_shell::group(ui, "Controle como mouse", |ui| mouse_rows(ui, config));
    widgets_shell::card_group(ui, |ui| buttons_table(ui, config));
}

fn mouse_rows(ui: &mut egui::Ui, config: &mut Config) {
    toggle_row(ui, config);
    widgets_shell::switch_row(
        ui,
        &mut config.gamepad.mouse.auto,
        "Ligar sozinho nas ferramentas",
        Some(
            "Ao abrir um recorte, uma imagem fixada, o histórico, as frases ou outro cartão do \
             ToolBox, o controle vira mouse; ao fechar, volta como estava (inclusive enquanto \
             houver imagem fixada: o controle fica como mouse até você fechar a imagem ou apertar \
             o botão liga/desliga). Se você ligou à mão, continua ligado.",
        ),
    );
    widgets_shell::setting_row(
        ui,
        "Velocidade do ponteiro",
        Some("Quanto o ponteiro anda com o analógico esquerdo no fim do curso."),
        300.0,
        |ui| {
            let mut value = config.gamepad.mouse.pointer_speed as f32;
            let chip = speed_chip(value);
            if widgets::slider_with_chip(ui, &mut value, POINTER_SPEED, chip).changed() {
                set_pointer_speed(&mut config.gamepad.mouse, value);
            }
        },
    );
    widgets_shell::setting_row(
        ui,
        "Velocidade da rolagem",
        Some("Quanto a página rola com o analógico direito."),
        300.0,
        |ui| {
            let mut value = config.gamepad.mouse.scroll_speed;
            let chip = scroll_chip(value);
            if widgets::slider_with_chip(ui, &mut value, SCROLL_SPEED, chip).changed() {
                set_scroll_speed(&mut config.gamepad.mouse, value);
            }
        },
    );
}

fn toggle_row(ui: &mut egui::Ui, config: &mut Config) {
    let shared = toggle_state(ui.ctx());
    let mut state = shared
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Recording::Got(code) = state {
        state = match toggle_refusal(config, code) {
            Some(why) => Recording::Failed(why),
            None => {
                set_toggle(config, Some(code));
                Recording::Idle
            }
        };
        *shared.lock().unwrap_or_else(PoisonError::into_inner) = state.clone();
    }
    let waiting = state == Recording::Waiting;
    let help = match &state {
        Recording::Waiting => "Aperte agora o botão no controle…".to_owned(),
        Recording::Failed(why) => why.clone(),
        _ => "Com o menu do controle aberto, um aperto liga o modo mouse e fecha o menu; com o modo \
              ligado, outro aperto desliga. Fora do menu, com o modo desligado, o botão vai para o \
              jogo normalmente. O item de menu \"Controle como mouse\" faz o mesmo que ligar. Com uma ferramenta aberta (como uma imagem fixada), o aperto desliga o \
              modo na hora e ele só volta quando você abrir outra ferramenta ou apertar de novo. \
              Para gravar o botão, desligue o modo mouse: com ele ligado o controle fica preso ao \
              ToolBox e nenhum aperto chega aqui."
            .to_owned(),
    };
    let current = config.gamepad.mouse.toggle;
    let title = match current {
        Some(code) => format!("Botão liga/desliga: {}", button_name(code)),
        None => "Botão liga/desliga: nenhum".to_owned(),
    };
    widgets_shell::setting_row(ui, &title, Some(&help), 260.0, |ui| {
        if widgets::secondary_button(
            ui,
            if waiting {
                "Gravando…"
            } else {
                "Gravar botão"
            },
        )
        .clicked()
            && !waiting
        {
            start_toggle_recording(ui.ctx());
        }
        if current.is_some() && widgets::secondary_button(ui, "Tirar").clicked() {
            set_toggle(config, None);
        }
    });
}

fn buttons_table(ui: &mut egui::Ui, config: &mut Config) {
    ui.add_space(8.0);
    let add_id = ui.make_persistent_id("toolbox-pad-mouse-add-recording");
    let add: Arc<Mutex<Recording>> = ui.data_mut(|d| {
        d.get_temp_mut_or_insert_with(add_id, || Arc::new(Mutex::new(Recording::Idle)))
            .clone()
    });
    let mut add_state = add.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Recording::Got(code) = add_state {
        add_state = match add_button(config, code) {
            Ok(()) => Recording::Idle,
            Err(why) => Recording::Failed(why),
        };
        *add.lock().unwrap_or_else(PoisonError::into_inner) = add_state.clone();
    }
    let adding = add_state == Recording::Waiting;
    ui.horizontal(|ui| {
        widgets_shell::section_title(ui, "Botões no modo mouse");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::secondary_button(ui, "Restaurar padrão").clicked() {
                restore_defaults(&mut config.gamepad.mouse);
                PICKER.with_borrow_mut(Picker::close);
            }
            if widgets::secondary_button(
                ui,
                if adding {
                    "Gravando…"
                } else {
                    "Adicionar botão"
                },
            )
            .clicked()
                && !adding
            {
                let trigger = config.gamepad.trigger;
                start_recording(
                    ui.ctx(),
                    add.clone(),
                    crate::pad_capture::CaptureKind::Shortcut { trigger },
                );
            }
        });
    });
    match &add_state {
        Recording::Waiting => {
            ui.label("Aperte agora o botão no controle (o modo mouse precisa estar desligado)…");
        }
        Recording::Failed(why) => {
            ui.label(why.as_str());
        }
        _ => {}
    }
    let mouse = &mut config.gamepad.mouse;
    let actions = action_options();
    let bindings: BTreeMap<u16, PadMouseBinding> = mouse.bindings();
    let defaults = PadMouseConfig::default_bindings();
    for code in table_buttons(mouse) {
        let Some(binding) = bindings.get(&code).cloned() else {
            continue;
        };
        let mut kind = kind_of(&binding);
        let err_id = ui.make_persistent_id(("pad-mouse-key-err", code));
        let key_error: Option<String> = ui.data(|d| d.get_temp(err_id));
        let help = key_error.unwrap_or_else(|| {
            match kind {
                Kind::Key => "Aperta esta tecla (confirme com Enter).",
                Kind::Action => "Faz esta ação do menu.",
                Kind::Nothing => "Não faz nada.",
            }
            .to_owned()
        });
        let mut toggle_picker: Option<(u16, bool)> = None;
        widgets_shell::chip_row(ui, &short_name(code), Some(&help), 480.0, |ui| {
            if !defaults.contains_key(&code) && widgets::secondary_button(ui, "Tirar").clicked() {
                mouse.buttons.remove(&code);
                close_picker(code);
            }
            // O controle da direita (tecla ou ação) vem primeiro: o layout é da direita.
            match &binding {
                PadMouseBinding::Key { combo } => {
                    // O texto em edição fica na interface: só vira configuração ao perder o
                    // foco ou com Enter, e só se for uma combinação válida.
                    let buf_id = ui.make_persistent_id(("pad-mouse-key-buf", code));
                    let mut text: String = ui
                        .data(|d| d.get_temp(buf_id))
                        .unwrap_or_else(|| combo.clone());
                    let mut response = None;
                    ui.allocate_ui(egui::vec2(120.0, 36.0), |ui| {
                        response = Some(widgets::field_36(
                            ui,
                            ("pad-mouse-key", code),
                            &mut text,
                            "enter",
                            "Tecla",
                            36.0,
                        ));
                    });
                    if let Some(response) = response {
                        if response.changed() {
                            ui.data_mut(|d| {
                                d.insert_temp(buf_id, text.clone());
                                d.remove::<String>(err_id);
                            });
                        }
                        if response.lost_focus() {
                            match commit_combo(mouse, code, &text) {
                                Ok(()) => ui.data_mut(|d| {
                                    d.remove::<String>(err_id);
                                }),
                                Err(why) => ui.data_mut(|d| {
                                    d.insert_temp(err_id, why);
                                }),
                            }
                        }
                        if !response.has_focus() {
                            ui.data_mut(|d| d.remove::<String>(buf_id));
                        }
                    }
                }
                PadMouseBinding::Action { action } => {
                    let full = match action {
                        Action::Launch { command } => {
                            format!("Abrir app: {}", launch_label(command, &actions))
                        }
                        _ => actions.iter().find(|o| &o.action == action).map_or_else(
                            || menu_model::action_label(action, &[]),
                            |o| o.name.clone(),
                        ),
                    };
                    // Sem passar da área dos controles: o texto inteiro vai no tooltip.
                    let max = ((ui.available_width() - 190.0) / 8.0).clamp(10.0, 40.0) as usize;
                    let open = PICKER.with_borrow(|p| p.code == Some(code));
                    let text =
                        format!("{} {}", ellipsize(&full, max), if open { "▴" } else { "▾" });
                    let on_picker_entry = actions
                        .iter()
                        .any(|o| o.picker && option_selected(o, Some(&binding), &actions));
                    if widgets::secondary_button(ui, &text)
                        .on_hover_text(full)
                        .clicked()
                    {
                        toggle_picker = Some((code, on_picker_entry));
                    }
                }
                PadMouseBinding::Nothing => {}
            }
            if widgets::segmented(ui, ("pad-mouse-kind", code), &mut kind, &kind_options())
                .changed()
            {
                set_kind(
                    mouse,
                    code,
                    kind,
                    &actions.iter().map(|o| o.action.clone()).collect::<Vec<_>>(),
                );
                if kind != Kind::Action {
                    close_picker(code);
                }
            }
        });
        if let Some((code, launch)) = toggle_picker {
            PICKER.with_borrow_mut(|p| {
                if p.code == Some(code) {
                    p.close();
                } else {
                    p.open(code, launch);
                }
            });
        }
        action_picker(ui, mouse, code, &actions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::pad_mouse::PadMouseBinding as B;

    const X: u16 = 0x133;

    #[test]
    fn toggle_refuses_trigger_a_b_and_the_click_triggers() {
        let mut config = Config::default();
        let trigger = config.gamepad.trigger;
        for code in [trigger, BTN_SOUTH, BTN_EAST, BTN_TL2, BTN_TR2] {
            assert!(toggle_refusal(&config, code).is_some(), "{code}");
        }
        assert!(toggle_refusal(&config, 0x13b).is_none());
        for code in [trigger, BTN_SOUTH, BTN_EAST] {
            config.gamepad.mouse.toggle = Some(code);
            assert!(config.validate().is_err());
        }
    }

    #[test]
    fn toggle_refuses_a_button_that_already_picks_a_menu_item_in_any_menu() {
        let mut config = Config::default();
        let item = |label: &str| toolbox_core::menu::MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::Repeat),
            items: Vec::new(),
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: Some(X),
        };
        config.menu.items.push(item("Repetir aqui"));
        let why = toggle_refusal(&config, X).expect("recusa");
        assert!(why.contains("Repetir aqui"), "{why}");
        // A mesma recusa vale para um menu extra (e a validação do núcleo concorda).
        let mut other = Config::default();
        let mut extra = other.menu.clone();
        extra.items.push(item("No extra"));
        other.menus.insert("extra".into(), extra);
        assert!(toggle_refusal(&other, X).is_some_and(|w| w.contains("No extra")));
        other.gamepad.mouse.toggle = Some(X);
        assert!(other.validate().is_err());
    }

    #[test]
    fn setting_the_toggle_drops_its_override_so_the_config_stays_valid() {
        let mut config = Config::default();
        config.gamepad.mouse.buttons.insert(0x136, B::Nothing);
        set_toggle(&mut config, Some(0x136));
        assert!(config.gamepad.mouse.buttons.is_empty());
        assert!(config.validate().is_ok(), "{:?}", config.validate());
        set_toggle(&mut config, None);
        assert_eq!(config.gamepad.mouse.toggle, None);
    }

    #[test]
    fn key_commit_refuses_empty_and_unknown_combos_and_keeps_the_old_value() {
        let mut mouse = PadMouseConfig::default();
        assert!(commit_combo(&mut mouse, BTN_SOUTH, "  ").is_err());
        assert!(commit_combo(&mut mouse, BTN_SOUTH, "ent").is_err());
        assert!(mouse.buttons.is_empty(), "nada foi gravado");
        assert!(commit_combo(&mut mouse, BTN_SOUTH, " Ctrl+C ").is_ok());
        assert_eq!(
            mouse.buttons.get(&BTN_SOUTH),
            Some(&B::Key {
                combo: "ctrl+c".into()
            })
        );
        let mut c = Config::default();
        c.gamepad.mouse = mouse;
        assert!(c.validate().is_ok());
    }

    #[test]
    fn add_button_starts_as_nothing_and_refuses_reserved_or_repeated_buttons() {
        let mut config = Config::default();
        assert!(add_button(&mut config, 0x136).is_ok());
        assert_eq!(config.gamepad.mouse.buttons.get(&0x136), Some(&B::Nothing));
        assert!(table_buttons(&config.gamepad.mouse).contains(&0x136));
        assert!(add_button(&mut config, 0x136).is_err(), "repetido");
        assert!(add_button(&mut config, BTN_TL2).is_err());
        assert!(
            add_button(&mut config, BTN_SOUTH).is_err(),
            "já está na tabela"
        );
        config.gamepad.mouse.toggle = Some(0x13b);
        assert!(add_button(&mut config, 0x13b).is_err());
        assert!(config.validate().is_ok());
    }

    #[test]
    fn default_table_lists_the_eight_default_buttons() {
        let mouse = PadMouseConfig::default();
        assert_eq!(
            table_buttons(&mouse),
            vec![0x130, 0x131, 0x133, 0x134, 0x220, 0x221, 0x222, 0x223]
        );
    }

    #[test]
    fn toggle_button_leaves_the_table() {
        let mouse = PadMouseConfig {
            toggle: Some(X),
            ..PadMouseConfig::default()
        };
        assert!(!table_buttons(&mouse).contains(&X));
    }

    #[test]
    fn changing_the_kind_keeps_the_config_valid_and_restoring_clears_it() {
        let mut c = Config::default();
        let actions: Vec<Action> = action_options().into_iter().map(|o| o.action).collect();
        assert!(!actions.is_empty());
        set_kind(&mut c.gamepad.mouse, X, Kind::Nothing, &actions);
        assert_eq!(c.gamepad.mouse.buttons.get(&X), Some(&B::Nothing));
        set_kind(&mut c.gamepad.mouse, X, Kind::Key, &actions);
        assert!(matches!(
            c.gamepad.mouse.buttons.get(&X),
            Some(B::Key { .. })
        ));
        set_kind(&mut c.gamepad.mouse, 0x136, Kind::Action, &actions);
        assert!(c.validate().is_ok(), "{:?}", c.validate());
        restore_defaults(&mut c.gamepad.mouse);
        assert!(c.gamepad.mouse.buttons.is_empty());
        assert_eq!(
            c.gamepad.mouse.bindings(),
            PadMouseConfig::default_bindings()
        );
    }

    #[test]
    fn choosing_the_default_again_drops_the_override() {
        let mut mouse = PadMouseConfig::default();
        set_binding(&mut mouse, BTN_SOUTH, B::Nothing);
        assert_eq!(mouse.buttons.len(), 1);
        set_binding(
            &mut mouse,
            BTN_SOUTH,
            B::Key {
                combo: "enter".into(),
            },
        );
        assert!(mouse.buttons.is_empty());
    }

    #[test]
    fn speeds_are_clamped_and_ignore_non_finite_values() {
        let mut mouse = PadMouseConfig::default();
        set_pointer_speed(&mut mouse, 99999.0);
        assert_eq!(mouse.pointer_speed, 4000);
        set_pointer_speed(&mut mouse, 1.0);
        assert_eq!(mouse.pointer_speed, 200);
        set_pointer_speed(&mut mouse, f32::NAN);
        assert_eq!(mouse.pointer_speed, 200);
        set_scroll_speed(&mut mouse, 9.0);
        assert_eq!(mouse.scroll_speed, 4.0);
        set_scroll_speed(&mut mouse, 0.0);
        assert_eq!(mouse.scroll_speed, 0.25);
        set_scroll_speed(&mut mouse, 1.234);
        assert_eq!(mouse.scroll_speed, 1.25);
        let mut c = Config::default();
        c.gamepad.mouse = mouse;
        assert!(c.validate().is_ok());
    }

    fn option(name: &str, category: Category, action: Action) -> ActionOption {
        ActionOption {
            name: name.into(),
            category,
            action,
            phrase: String::new(),
            example: String::new(),
            picker: false,
        }
    }

    fn launch(args: &[&str]) -> Action {
        Action::Launch {
            command: args.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    fn names(options: &[ActionOption], q: &str) -> Vec<String> {
        filter_options(options, q)
            .into_iter()
            .map(|o| o.name.clone())
            .collect()
    }

    #[test]
    fn action_search_ignores_case_and_accents_and_matches_name_or_category() {
        let options = vec![
            option("Capturar região", Category::Capture, Action::PinRegion),
            option("Histórico", Category::System, Action::ClipboardHistory),
            option("Repetir", Category::System, Action::Repeat),
        ];
        assert_eq!(names(&options, "HISTORICO"), vec!["Histórico"]);
        assert_eq!(names(&options, "  regiao "), vec!["Capturar região"]);
        assert_eq!(names(&options, "sistema"), vec!["Histórico", "Repetir"]);
        assert_eq!(names(&options, "captura"), vec!["Capturar região"]);
        assert_eq!(names(&options, "").len(), 3);
        assert!(names(&options, "zzz").is_empty());
    }

    #[test]
    fn the_table_search_is_the_same_as_the_editor_search() {
        let options = action_options();
        let entries = menu_model::catalog(DictationMode::Plain);
        for q in [
            "spotify",
            "abrir app",
            "ABRIR APLICATIVO",
            "sistema",
            "tema",
            "ditado",
        ] {
            let editor: std::collections::BTreeSet<String> = menu_model::search(&entries, None, q)
                .into_iter()
                .filter(|e| matches!(e.kind, EntryKind::Action(_)))
                .map(|e| e.item_name().to_owned())
                .collect();
            let table: std::collections::BTreeSet<String> =
                names(&options, q).into_iter().collect();
            // A tabela não repete ações iguais (o catálogo tem dois cartões de ditado com a mesma
            // ação), então ela é um subconjunto do editor e nunca perde um achado.
            assert!(
                table.is_subset(&editor),
                "consulta {q:?}: {table:?} / {editor:?}"
            );
            assert!(!table.is_empty(), "{q:?}");
        }
        // Frase/exemplo: "spotify" acha a mídia, como no editor.
        assert!(
            names(&options, "spotify")
                .iter()
                .any(|n| n == "Tocar ou pausar")
        );
        assert!(
            names(&options, "abrir app")
                .iter()
                .any(|n| n == "Abrir aplicativo")
        );
        assert!(options.iter().all(|o| !o.name.ends_with('…')));
    }

    #[test]
    fn only_the_generic_entry_asks_for_the_app_list_and_concrete_launches_apply_directly() {
        let options = action_options();
        let generic: Vec<_> = options.iter().filter(|o| o.picker).collect();
        assert_eq!(generic.len(), 1);
        assert_eq!(generic[0].name, "Abrir aplicativo");
        let settings = options
            .iter()
            .find(|o| o.name == "Configurações")
            .expect("catálogo tem Configurações");
        assert!(is_launch(&settings.action) && !settings.picker);
        // "Configurações" grava o Launch direto e fica marcada sozinha.
        let mut mouse = PadMouseConfig::default();
        set_binding(
            &mut mouse,
            X,
            B::Action {
                action: settings.action.clone(),
            },
        );
        let current = mouse.bindings().get(&X).cloned();
        let marked: Vec<_> = options
            .iter()
            .filter(|o| option_selected(o, current.as_ref(), &options))
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(marked, vec!["Configurações"]);
        // Um app escolhido na lista marca só a entrada genérica.
        set_binding(
            &mut mouse,
            X,
            B::Action {
                action: launch(&["flatpak", "run", "org.x.Y"]),
            },
        );
        let current = mouse.bindings().get(&X).cloned();
        let marked: Vec<_> = options
            .iter()
            .filter(|o| option_selected(o, current.as_ref(), &options))
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(marked, vec!["Abrir aplicativo"]);
    }

    #[test]
    fn the_picker_is_stale_after_removing_restoring_or_changing_the_kind() {
        let actions: Vec<Action> = action_options().into_iter().map(|o| o.action).collect();
        let mut mouse = PadMouseConfig::default();
        // Botão extra com ação: o seletor vale; ao tirar, deixa de valer; ao readicionar
        // (começa em "Nada") também não vale.
        let mut c = Config::default();
        add_button(&mut c, 0x136).expect("adiciona");
        c.gamepad.mouse = mouse.clone();
        add_button(&mut c, 0x136).expect("adiciona");
        set_kind(&mut c.gamepad.mouse, 0x136, Kind::Action, &actions);
        assert!(picker_valid(&c.gamepad.mouse, 0x136));
        c.gamepad.mouse.buttons.remove(&0x136);
        assert!(!picker_valid(&c.gamepad.mouse, 0x136));
        add_button(&mut c, 0x136).expect("adiciona de novo");
        assert!(!picker_valid(&c.gamepad.mouse, 0x136), "volta como Nada");
        // Botão padrão (A = tecla): restaurar depois de virar ação invalida o seletor.
        set_kind(&mut mouse, BTN_SOUTH, Kind::Action, &actions);
        assert!(picker_valid(&mouse, BTN_SOUTH));
        restore_defaults(&mut mouse);
        assert!(!picker_valid(&mouse, BTN_SOUTH));
        set_kind(&mut mouse, BTN_SOUTH, Kind::Action, &actions);
        set_kind(&mut mouse, BTN_SOUTH, Kind::Nothing, &actions);
        assert!(!picker_valid(&mouse, BTN_SOUTH));
    }

    #[test]
    fn launch_labels_use_the_catalog_name_or_the_distinctive_part_and_are_ellipsized() {
        let options = action_options();
        assert_eq!(
            launch_label(&["toolbox-settings".to_owned()], &options),
            "Configurações"
        );
        let argv = |a: &[&str]| -> Vec<String> { a.iter().map(|x| (*x).to_owned()).collect() };
        let one = launch_label(&argv(&["flatpak", "run", "org.mozilla.firefox"]), &options);
        let two = launch_label(
            &argv(&["flatpak", "run", "--branch=stable", "org.gimp.GIMP"]),
            &options,
        );
        assert_eq!(one, "flatpak org.mozilla.firefox");
        assert_eq!(two, "flatpak org.gimp.GIMP");
        assert_ne!(one, two);
        assert_eq!(
            launch_label(
                &argv(&["/opt/muito/longo/caminho/meu-app", "--x"]),
                &options
            ),
            "meu-app"
        );
        assert_eq!(ellipsize("curto", 10), "curto");
        let cut = ellipsize("um-rotulo-bem-comprido-demais", 10);
        assert_eq!(cut.chars().count(), 10);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn choosing_an_app_stores_its_launch_and_keeps_the_config_valid() {
        let mut c = Config::default();
        let app = AppEntry {
            id: "kde-konsole.desktop".into(),
            name: "Konsole".into(),
            icon: Some("utilities-terminal".into()),
            command: vec!["konsole".into(), "--new-tab".into()],
        };
        set_launch(&mut c.gamepad.mouse, X, &app);
        assert_eq!(
            c.gamepad.mouse.buttons.get(&X),
            Some(&B::Action {
                action: launch(&["konsole", "--new-tab"])
            })
        );
        assert!(c.validate().is_ok(), "{:?}", c.validate());
        assert_eq!(kind_of(&c.gamepad.mouse.bindings()[&X]), Kind::Action);
    }

    #[test]
    fn menu_catalog_offers_the_mouse_action_and_the_table_offers_dictation() {
        let entries = menu_model::catalog(DictationMode::Plain);
        assert!(
            entries
                .iter()
                .any(|e| matches!(&e.kind, EntryKind::Action(Action::PadMouse)))
        );
        let options = action_options();
        assert!(
            options
                .iter()
                .any(|o| matches!(o.action, Action::Dictation { .. }))
        );
        assert_eq!(short_name(0x220), "D-pad ↑");
        assert_eq!(short_name(0x130), "A");
    }
}
