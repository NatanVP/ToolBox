//! Seção "Controle" da aba Controle da página Menu: liga o controle, grava o botão-gatilho apertando-o no
//! próprio controle e ajusta a zona morta do analógico.
//!
//! A gravação lê o controle só para leitura, sem grab, e só enquanto o botão "Gravar" espera
//! (no máximo [`crate::pad_capture::RECORD_TIMEOUT`]); nenhum botão apertado é registrado em log.

use crate::{widgets, widgets_shell};
use eframe::egui;
use std::sync::{Arc, Mutex, PoisonError};
use toolbox_core::{
    Config,
    config::{GAMEPAD_DEADZONE_RANGE, GAMEPAD_LONG_PRESS_RANGE_MS},
};

/// Estado da gravação do botão, compartilhado com a thread que espera o controle.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Recording {
    Idle,
    Waiting,
    Got(u16),
    Failed(String),
}

/// Nome legível de um código evdev de botão de controle (o que o usuário vê no controle).
pub fn button_name(code: u16) -> String {
    let known = match code {
        0x130 => "A (BTN_SOUTH)",
        0x131 => "B (BTN_EAST)",
        0x133 => "X (BTN_NORTH)",
        0x134 => "Y (BTN_WEST)",
        0x136 => "LB (BTN_TL)",
        0x137 => "RB (BTN_TR)",
        0x138 => "LT (BTN_TL2)",
        0x139 => "RT (BTN_TR2)",
        0x13a => "View / Back / Menos (BTN_SELECT)",
        0x13b => "Menu / Start / Mais (BTN_START)",
        0x13c => "Guide / Home (BTN_MODE)",
        0x13d => "Clique do analógico esquerdo (BTN_THUMBL)",
        0x13e => "Clique do analógico direito (BTN_THUMBR)",
        _ => "",
    };
    if known.is_empty() {
        format!("botão {code} (código evdev)")
    } else {
        known.to_owned()
    }
}

fn set_deadzone(config: &mut Config, value: f32) {
    if value.is_finite() {
        config.gamepad.deadzone = value.clamp(
            *GAMEPAD_DEADZONE_RANGE.start(),
            *GAMEPAD_DEADZONE_RANGE.end(),
        );
    }
}

/// Grava o tempo de segurar do controle, dentro da faixa aceita pela configuração.
fn set_hold(config: &mut Config, ms: f32) {
    if ms.is_finite() {
        let ms = ms.round().clamp(
            *GAMEPAD_LONG_PRESS_RANGE_MS.start() as f32,
            *GAMEPAD_LONG_PRESS_RANGE_MS.end() as f32,
        );
        config.gamepad.long_press_ms = Some(ms as u32);
    }
}

/// Por que o botão não serve de gatilho do menu: já abre o Alt+Tab, liga o modo mouse ou
/// escolhe um item de algum menu (`None` = serve).
pub fn trigger_refusal(config: &Config, code: u16) -> Option<String> {
    if config.gamepad.switcher == Some(code) {
        return Some("Esse botão abre o Alt+Tab do controle. Escolha outro.".into());
    }
    if config.gamepad.mouse.toggle == Some(code) {
        return Some("Esse botão liga e desliga o modo mouse. Escolha outro.".into());
    }
    item_refusal(config, code)
}

/// Aplica o resultado de uma gravação; `true` se mudou o gatilho. Um botão recusado
/// ([`trigger_refusal`]) vira o aviso que a tela mostra, sem mudar nada.
fn apply_recording(config: &mut Config, rec: &mut Recording) -> bool {
    let Recording::Got(code) = *rec else {
        return false;
    };
    if let Some(why) = trigger_refusal(config, code) {
        *rec = Recording::Failed(why);
        return false;
    }
    if code == config.gamepad.trigger {
        return false;
    }
    config.gamepad.trigger = code;
    true
}

/// Por que o botão não serve para abrir o Alt+Tab (`None` = serve; o Guide serve). Recusa o
/// gatilho do menu, A, B, o liga/desliga do mouse, os botões do modo mouse e os atalhos de item.
pub fn switcher_refusal(config: &Config, code: u16) -> Option<String> {
    use toolbox_core::pad_mouse::{BTN_EAST, BTN_SOUTH};
    if code == config.gamepad.trigger {
        return Some("Esse é o botão que abre o menu. Escolha outro.".into());
    }
    if matches!(code, BTN_SOUTH | BTN_EAST) {
        return Some("A e B guiam o seletor (confirmar e cancelar). Escolha outro botão.".into());
    }
    if (0x220..=0x223).contains(&code) {
        return Some("As direções do D-pad não abrem o seletor. Escolha outro botão.".into());
    }
    if config.gamepad.mouse.toggle == Some(code) {
        return Some("Esse botão liga e desliga o modo mouse. Escolha outro.".into());
    }
    if config.gamepad.mouse.buttons.contains_key(&code) {
        return Some("Esse botão já tem uma ação no modo mouse. Escolha outro.".into());
    }
    item_refusal(config, code)
}

/// Recusa o botão que já escolhe um item de algum menu (o principal, os extras ou os dos
/// perfis). Na página Menu, `config` traz os menus em edição, ainda não salvos.
pub fn item_refusal(config: &Config, code: u16) -> Option<String> {
    let menus = std::iter::once(&config.menu)
        .chain(config.menus.values())
        .chain(config.profiles.iter().filter_map(|p| p.menu.as_ref()));
    for menu in menus {
        if let Some(label) = menu.items_with_pad_button(code).into_iter().next() {
            return Some(format!(
                "Esse botão já escolhe o item «{label}» do menu. Escolha outro."
            ));
        }
    }
    None
}

/// Aviso que acompanha o Guide (`BTN_MODE`) como botão do Alt+Tab: o Steam o usa para abrir o
/// Big Picture. O Guide continua permitido (a escolha é da pessoa); só se avisa.
pub const GUIDE_STEAM_WARNING: &str = "O Steam usa este botão para abrir o Big Picture. Desligue isso no Steam (Configurações › Controle › botão Guia) ou escolha outro.";

fn guide_warning(code: Option<u16>) -> Option<&'static str> {
    (code == Some(toolbox_linux::gamepad::BTN_MODE)).then_some(GUIDE_STEAM_WARNING)
}

/// Grava o botão apertado no Alt+Tab, ou devolve o aviso de por que não serve.
fn commit_switcher(config: &mut Config, code: u16) -> Recording {
    match switcher_refusal(config, code) {
        Some(why) => Recording::Failed(why),
        None => {
            set_switcher(config, Some(code));
            Recording::Idle
        }
    }
}

/// Define (ou limpa) o botão do Alt+Tab do controle.
fn set_switcher(config: &mut Config, code: Option<u16>) {
    config.gamepad.switcher = code;
}

fn deadzone_chip(value: f32) -> String {
    format!("{:.0}%", value * 100.0)
}

/// Estados das gravações, globais na janela: a lista "Botões do controle" da página Menu e
/// as linhas completas desta seção esperam o mesmo aperto.
const TRIGGER_ID: &str = "toolbox-pad-recording";
const SWITCHER_ID: &str = "toolbox-pad-switcher-recording";

fn recording_state(ctx: &egui::Context, name: &str) -> Arc<Mutex<Recording>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with(egui::Id::unique(name), || {
            Arc::new(Mutex::new(Recording::Idle))
        })
        .clone()
    })
}

fn waiting(ctx: &egui::Context, name: &str) -> bool {
    *recording_state(ctx, name)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        == Recording::Waiting
}

/// Espera o botão (só leitura, sem grab). Começar esta gravação cancela qualquer outra do
/// controle que esperava na janela ([`crate::pad_capture`]).
fn start_recording(ctx: &egui::Context, name: &str, kind: crate::pad_capture::CaptureKind) {
    let shared = recording_state(ctx, name);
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

/// Começa a gravar o botão que abre o menu (`gamepad.trigger`).
pub fn start_trigger_recording(ctx: &egui::Context) {
    start_recording(ctx, TRIGGER_ID, crate::pad_capture::CaptureKind::Any);
}

/// Começa a gravar o botão do Alt+Tab (`gamepad.switcher`).
pub fn start_switcher_recording(ctx: &egui::Context, trigger: u16) {
    start_recording(
        ctx,
        SWITCHER_ID,
        crate::pad_capture::CaptureKind::Switcher { trigger },
    );
}

pub fn trigger_waiting(ctx: &egui::Context) -> bool {
    waiting(ctx, TRIGGER_ID)
}

pub fn switcher_waiting(ctx: &egui::Context) -> bool {
    waiting(ctx, SWITCHER_ID)
}

/// Nome curto do botão para um selo ("LB", "View", "R3"); desconhecido vira `B<código>`.
pub fn button_tag(code: u16) -> String {
    match code {
        0x130 => "A".into(),
        0x131 => "B".into(),
        0x13a => "View".into(),
        0x13b => "Menu".into(),
        0x13c => "Guide".into(),
        0x220 => "↑".into(),
        0x221 => "↓".into(),
        0x222 => "←".into(),
        0x223 => "→".into(),
        other => toolbox_core::menu::pad_button_name(other),
    }
}

/// Qual botão definido uma linha de "Botões do controle" mostra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binding {
    Trigger,
    Switcher,
    Toggle,
}

/// Linha de "Botões do controle" na aba Controle da página Menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingRow {
    pub binding: Binding,
    pub code: Option<u16>,
    /// Nome curto no selo ("LB", "View"); `—` sem botão.
    pub tag: String,
    pub name: &'static str,
    pub what: &'static str,
}

/// Os três botões definidos do controle: abrir o menu, Alt+Tab e liga/desliga do modo mouse.
pub fn binding_rows(config: &Config) -> [BindingRow; 3] {
    let row = |binding, code: Option<u16>, name, what| BindingRow {
        binding,
        code,
        tag: code.map_or_else(|| "—".to_owned(), button_tag),
        name,
        what,
    };
    [
        row(
            Binding::Trigger,
            Some(config.gamepad.trigger),
            "Abrir o menu",
            "Segurar",
        ),
        row(
            Binding::Switcher,
            config.gamepad.switcher,
            "Alt+Tab",
            if config.gamepad.switcher.is_some() {
                "Segurar"
            } else {
                "Sem botão"
            },
        ),
        row(
            Binding::Toggle,
            config.gamepad.mouse.toggle,
            "Modo mouse",
            if config.gamepad.mouse.toggle.is_some() {
                "Liga e desliga"
            } else {
                "Sem botão"
            },
        ),
    ]
}

/// A seção "Controle".
pub fn pad_section(ui: &mut egui::Ui, config: &mut Config) {
    widgets_shell::group(ui, "Controle", |ui| pad_rows(ui, config));
}

fn pad_rows(ui: &mut egui::Ui, config: &mut Config) {
    widgets_shell::switch_row(
        ui,
        &mut config.gamepad.enabled,
        "Usar o controle",
        Some(
            "Segure o botão-gatilho para abrir o menu; o analógico direito ativa o item na hora, o \
             esquerdo e o D-pad só destacam (A ativa) e B volta. O jogo continua recebendo tudo, menos com o menu aberto.",
        ),
    );
    widgets_shell::switch_row(
        ui,
        &mut config.gamepad.stay_open,
        "Manter o menu aberto ao soltar",
        Some(
            "Soltar o botão-gatilho não fecha nem ativa nada: só A, o analógico direito, o botão \
             de atalho de um item ou B na raiz encerram.",
        ),
    );
    widgets_shell::switch_row(
        ui,
        &mut config.gamepad.block_game,
        "Pausar o controle no jogo com o menu aberto",
        Some(
            "Com o menu do controle aberto, o jogo fica sem o controle até o menu fechar (no \
             máximo 2 minutos). Só vale para jogos que leem o controle pelo sistema (evdev); \
             os que leem direto (hidraw, SDL HIDAPI) continuam recebendo. Ao fechar, o jogo \
             vê o botão-gatilho ser solto (um View segurado durante o menu, não um segundo \
             clique) e os analógicos voltarem ao lugar real.",
        ),
    );
    let shared = recording_state(ui.ctx(), TRIGGER_ID);
    let mut state = shared
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if apply_recording(config, &mut state) {
        state = Recording::Idle;
        *shared.lock().unwrap_or_else(PoisonError::into_inner) = Recording::Idle;
    } else if matches!(state, Recording::Failed(_)) {
        *shared.lock().unwrap_or_else(PoisonError::into_inner) = state.clone();
    }
    let help = match &state {
        Recording::Waiting => "Aperte agora o botão no controle…".to_owned(),
        Recording::Failed(why) => why.clone(),
        _ => "Segure este botão por um instante para abrir o menu (A, B e Guide ficam de fora)."
            .to_owned(),
    };
    widgets_shell::setting_row(
        ui,
        &format!("Botão: {}", button_name(config.gamepad.trigger)),
        Some(&help),
        150.0,
        |ui| {
            let waiting = state == Recording::Waiting;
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
                start_trigger_recording(ui.ctx());
            }
        },
    );
    switcher_row(ui, config);
    widgets_shell::setting_row(
        ui,
        "Tempo de segurar",
        Some(
            "Quanto segurar o botão-gatilho do controle até o menu abrir. É independente do \
             tempo dos botões do mouse (página Menu); no começo os dois são iguais.",
        ),
        300.0,
        |ui| {
            let mut value = config.pad_long_press_ms() as f32;
            let chip = format!("{} ms", value as u32);
            let range = *GAMEPAD_LONG_PRESS_RANGE_MS.start() as f32
                ..=*GAMEPAD_LONG_PRESS_RANGE_MS.end() as f32;
            if widgets::slider_with_chip(ui, &mut value, range, chip).changed() {
                set_hold(config, value);
            }
        },
    );
    widgets_shell::setting_row(
        ui,
        "Zona morta do analógico",
        Some("Quanto o analógico precisa se mover antes de apontar um item."),
        300.0,
        |ui| {
            let mut value = config.gamepad.deadzone;
            let chip = deadzone_chip(value);
            if widgets::slider_with_chip(ui, &mut value, GAMEPAD_DEADZONE_RANGE, chip).changed() {
                set_deadzone(config, value);
            }
        },
    );
}

/// "Botão do Alt+Tab": grava apertando o botão no controle, ou limpa.
fn switcher_row(ui: &mut egui::Ui, config: &mut Config) {
    let shared = recording_state(ui.ctx(), SWITCHER_ID);
    let mut state = shared
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Recording::Got(code) = state {
        state = commit_switcher(config, code);
        *shared.lock().unwrap_or_else(PoisonError::into_inner) = state.clone();
    }
    let waiting = state == Recording::Waiting;
    let help = match &state {
        Recording::Waiting => "Aperte agora o botão no controle…".to_owned(),
        Recording::Failed(why) => why.clone(),
        _ if guide_warning(config.gamepad.switcher).is_some() => GUIDE_STEAM_WARNING.to_owned(),
        _ => "Segure este botão pelo tempo de segurar para abrir o seletor de janelas radial. \
              O analógico direito aponta e escolhe na hora (empurre até o fim sobre um app para \
              ver as janelas dele); o esquerdo e o D-pad destacam e A confirma; B cancela; LB e RB trocam a \
              página das miniaturas. O estilo \
              (Radial ou Miniaturas) segue o do Alt+Tab do mouse; sem ele, Radial. O botão do \
              meio (Guide) pode ser usado."
            .to_owned(),
    };
    let current = config.gamepad.switcher;
    let title = match current {
        Some(code) => format!("Botão do Alt+Tab: {}", button_name(code)),
        None => "Botão do Alt+Tab: nenhum".to_owned(),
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
            start_switcher_recording(ui.ctx(), config.gamepad.trigger);
        }
        if current.is_some() && widgets::secondary_button(ui, "Tirar").clicked() {
            set_switcher(config, None);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn binding_rows_name_the_three_defined_buttons() {
        let mut config = Config::default();
        config.gamepad.switcher = None;
        config.gamepad.mouse.toggle = None;
        let rows = super::binding_rows(&config);
        assert_eq!(rows[0].tag, "View");
        assert_eq!(rows[0].name, "Abrir o menu");
        assert_eq!((rows[1].tag.as_str(), rows[1].what), ("—", "Sem botão"));
        config.gamepad.trigger = 0x136;
        config.gamepad.switcher = Some(0x13e);
        config.gamepad.mouse.toggle = Some(0x13a);
        let rows = super::binding_rows(&config);
        let tags: Vec<_> = rows.iter().map(|r| r.tag.as_str()).collect();
        assert_eq!(tags, ["LB", "R3", "View"]);
        assert_eq!(rows[2].what, "Liga e desliga");
        assert_eq!(super::button_tag(0x2c0), "B704");
    }

    use super::*;

    #[test]
    fn button_names_cover_the_known_codes_and_fall_back_to_the_number() {
        assert!(button_name(0x13a).contains("BTN_SELECT"));
        assert!(button_name(0x130).starts_with('A'));
        assert_eq!(button_name(0x2c1), "botão 705 (código evdev)");
    }

    #[test]
    fn deadzone_is_clamped_and_ignores_non_finite_values() {
        let mut c = Config::default();
        set_deadzone(&mut c, 5.0);
        assert_eq!(c.gamepad.deadzone, 0.9);
        set_deadzone(&mut c, 0.0);
        assert_eq!(c.gamepad.deadzone, 0.1);
        set_deadzone(&mut c, f32::NAN);
        assert_eq!(c.gamepad.deadzone, 0.1);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn the_menu_trigger_refuses_the_switcher_and_the_mouse_toggle_buttons() {
        let mut c = Config::default();
        c.gamepad.switcher = Some(0x133);
        c.gamepad.mouse.toggle = Some(0x13b);
        for code in [0x133, 0x13b] {
            let mut rec = Recording::Got(code);
            assert!(!apply_recording(&mut c, &mut rec));
            assert!(matches!(rec, Recording::Failed(_)), "{code}");
            assert_eq!(c.gamepad.trigger, 0x13a, "o gatilho não mudou");
        }
    }

    #[test]
    fn guide_as_the_switcher_warns_about_the_steam_big_picture() {
        assert_eq!(guide_warning(Some(0x13c)), Some(GUIDE_STEAM_WARNING));
        assert!(GUIDE_STEAM_WARNING.contains("Big Picture"));
        assert!(GUIDE_STEAM_WARNING.contains("Configurações › Controle › botão Guia"));
        // Outros botões e "nenhum" não avisam; o Guide segue permitido (só se avisa).
        assert_eq!(guide_warning(Some(0x13e)), None);
        assert_eq!(guide_warning(None), None);
        assert_eq!(switcher_refusal(&Config::default(), 0x13c), None);
    }

    #[test]
    fn recording_guide_for_the_switcher_persists_it_on_the_config() {
        let mut c = Config::default();
        assert_eq!(commit_switcher(&mut c, 0x13c), Recording::Idle);
        assert_eq!(c.gamepad.switcher, Some(0x13c));
        assert!(c.validate().is_ok());
        // O D-pad digital é recusado e nada muda.
        let mut c = Config::default();
        assert!(matches!(
            commit_switcher(&mut c, 0x220),
            Recording::Failed(_)
        ));
        assert_eq!(c.gamepad.switcher, None);
    }

    #[test]
    fn the_switcher_button_accepts_guide_and_refuses_reserved_buttons() {
        let mut c = Config::default();
        assert_eq!(switcher_refusal(&c, 0x13c), None, "o Guide serve");
        assert_eq!(switcher_refusal(&c, 0x133), None);
        assert!(switcher_refusal(&c, c.gamepad.trigger).is_some());
        assert!(switcher_refusal(&c, 0x130).is_some());
        assert!(switcher_refusal(&c, 0x131).is_some());
        c.gamepad.mouse.toggle = Some(0x13b);
        assert!(switcher_refusal(&c, 0x13b).is_some());
        set_switcher(&mut c, Some(0x13c));
        assert!(c.validate().is_ok());
        set_switcher(&mut c, None);
        assert_eq!(c.gamepad.switcher, None);
        // E o liga/desliga e a tabela do mouse recusam o botão do Alt+Tab.
        set_switcher(&mut c, Some(0x13c));
        assert!(crate::pad_mouse_section::toggle_refusal(&c, 0x13c).is_some());
        assert!(crate::pad_mouse_section::add_button(&mut c, 0x13c).is_err());
    }

    #[test]
    fn hold_time_starts_equal_to_the_mouse_one_and_then_is_independent() {
        let mut c = Config::default();
        c.input.long_press_ms = 400;
        assert_eq!(c.pad_long_press_ms(), 400);
        set_hold(&mut c, 900.0);
        assert_eq!((c.pad_long_press_ms(), c.input.long_press_ms), (900, 400));
        set_hold(&mut c, 5.0);
        assert_eq!(c.pad_long_press_ms(), 150);
        set_hold(&mut c, 99999.0);
        assert_eq!(c.pad_long_press_ms(), 2000);
        set_hold(&mut c, 1750.0);
        assert_eq!(c.pad_long_press_ms(), 1750);
        set_hold(&mut c, f32::NAN);
        assert_eq!(c.pad_long_press_ms(), 1750);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn a_recorded_button_replaces_the_trigger_once() {
        let mut c = Config::default();
        assert!(!apply_recording(&mut c, &mut Recording::Waiting));
        assert!(!apply_recording(&mut c, &mut Recording::Failed("x".into())));
        let same = c.gamepad.trigger;
        assert!(!apply_recording(&mut c, &mut Recording::Got(same)));
        assert!(apply_recording(&mut c, &mut Recording::Got(0x2c0)));
        assert_eq!(c.gamepad.trigger, 0x2c0);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn a_button_of_a_menu_item_is_not_the_trigger() {
        let mut c = Config::default();
        c.menu.items[1].pad_button = Some(0x133);
        let mut rec = Recording::Got(0x133);
        assert!(!apply_recording(&mut c, &mut rec));
        assert!(matches!(rec, Recording::Failed(why) if why.contains("item")));
        assert_ne!(c.gamepad.trigger, 0x133);
    }
}
