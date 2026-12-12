//! Perfis por aplicativo e bloqueio dos gestos (tela cheia, jogos, apps excluídos).
//!
//! `resolve` é uma função pura: recebe a configuração e a janela ativa e devolve o
//! menu, os papéis dos botões e se os gestos ficam ligados. O daemon a chama a cada
//! `ActiveWindow` e a cada recarga da configuração.
//!
//! Padrões de `apps`, `input.excluded_apps` e `input.game_apps` são o `app_id`
//! (resourceClass no KWin) exato ou um glob simples com `*` (qualquer sequência) e
//! `?` (um caractere). A comparação ignora maiúsculas/minúsculas ASCII.
//!
//! Tela cheia vem do `fullScreen` do KWin. Uma janela maximizada **não** conta como
//! tela cheia, mesmo cobrindo a saída inteira (evidência na Task 5 da Fase 2).

use serde::{Deserialize, Serialize};

use crate::action::{Action, WindowSwitcher, is_window_switch_combo};
use crate::config::{ButtonRole, ButtonsConfig, Config};
use crate::event::WindowInfo;
use crate::menu::Menu;

/// Um perfil: vale para a janela ativa cujo `app_id` casar com algum padrão.
/// O primeiro perfil que casar vence (ordem do arquivo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Nome livre, para logs e para o usuário se achar no arquivo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `app_id` exatos ou globs simples (`steam_app_*`).
    pub apps: Vec<String>,
    /// Desliga os gestos neste app (os botões laterais passam direto).
    #[serde(default)]
    pub disabled: bool,
    /// Menu próprio; ausente = menu global.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<Menu>,
    /// Papéis próprios; cada botão ausente herda o global.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buttons: Option<ButtonsOverride>,
}

/// Troca o papel de um ou dos dois botões.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonsOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<ButtonRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward: Option<ButtonRole>,
}

impl Profile {
    pub fn matches(&self, app_id: &str) -> bool {
        !app_id.is_empty() && self.apps.iter().any(|pattern| glob_match(pattern, app_id))
    }

    /// Nome para logs: `name`, ou o primeiro padrão.
    pub fn label(&self) -> &str {
        self.name
            .as_deref()
            .or(self.apps.first().map(String::as_str))
            .unwrap_or("perfil")
    }

    pub(crate) fn validate(&self, index: usize, errors: &mut Vec<String>) {
        let at = format!("profiles[{index}]");
        if self.apps.is_empty() {
            errors.push(format!("{at}.apps vazio"));
        }
        if self.apps.iter().any(|pattern| pattern.trim().is_empty()) {
            errors.push(format!("{at}.apps com padrão vazio"));
        }
        if self.disabled && (self.menu.is_some() || self.buttons.is_some()) {
            errors.push(format!(
                "{at}: disabled = true não combina com menu ou buttons"
            ));
        }
        if let Some(menu) = &self.menu
            && let Err(menu_errors) = menu.validate()
        {
            errors.extend(menu_errors.into_iter().map(|e| format!("{at}.{e}")));
        }
    }
}

/// Por que os gestos estão desligados para a janela ativa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// Janela em tela cheia (`input.disable_in_fullscreen`).
    Fullscreen,
    /// `app_id` casou com `input.game_apps`.
    Game,
    /// `app_id` casou com `input.excluded_apps`.
    ExcludedApp,
    /// O perfil do app tem `disabled = true`.
    ProfileDisabled,
}

/// Resultado de `resolve`: o que vale para a janela ativa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    pub menu: Menu,
    pub buttons: ButtonsConfig,
    /// `false` = os botões laterais passam direto (`input.set_enabled(false)`).
    pub gestures_enabled: bool,
    /// Motivo do bloqueio, para o tray e os logs; `None` com gestos ligados.
    pub block: Option<Block>,
    /// Índice em `config.profiles` do perfil aplicado.
    pub profile: Option<usize>,
}

/// Menu, papéis e estado dos gestos para `window`. Sem efeitos colaterais.
pub fn resolve(config: &Config, window: &WindowInfo) -> Effective {
    let app = window.app_id.as_str();
    let profile = config.profiles.iter().position(|p| p.matches(app));
    let chosen = profile.map(|index| &config.profiles[index]);
    let any = |patterns: &[String]| !app.is_empty() && patterns.iter().any(|p| glob_match(p, app));

    let block = if config.input.disable_in_fullscreen && window.fullscreen {
        Some(Block::Fullscreen)
    } else if any(&config.input.game_apps) {
        Some(Block::Game)
    } else if any(&config.input.excluded_apps) {
        Some(Block::ExcludedApp)
    } else if chosen.is_some_and(|p| p.disabled) {
        Some(Block::ProfileDisabled)
    } else {
        None
    };

    let mut buttons = config.buttons.clone();
    if let Some(overrides) = chosen.and_then(|p| p.buttons.as_ref()) {
        let is_window_combo = |role: &ButtonRole| {
            matches!(
                role,
                ButtonRole::Action {
                    action: Action::Keys { combo }
                } if is_window_switch_combo(combo)
            )
        };
        if let Some(role) = &overrides.back {
            buttons.back = role.clone();
            if !is_window_combo(role) {
                buttons.window_switcher.back = WindowSwitcher::Kde;
            }
        }
        if let Some(role) = &overrides.forward {
            buttons.forward = role.clone();
            if !is_window_combo(role) {
                buttons.window_switcher.forward = WindowSwitcher::Kde;
            }
        }
    }
    let menu = chosen
        .and_then(|p| p.menu.clone())
        .unwrap_or_else(|| config.menu.clone());

    Effective {
        menu,
        buttons,
        gestures_enabled: block.is_none(),
        block,
        profile,
    }
}

/// Glob simples: `*` = qualquer sequência, `?` = um caractere; o resto é literal.
/// Ignora maiúsculas/minúsculas ASCII. Sem recursão exponencial (backtracking
/// só do último `*`).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let t: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((star_pi, star_ti)) = star {
            pi = star_pi + 1;
            ti = star_ti + 1;
            star = Some((star_pi, star_ti + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{Action, DictationMode};
    use crate::menu::MenuItem;

    fn window(app: &str, fullscreen: bool) -> WindowInfo {
        WindowInfo {
            app_id: app.into(),
            pid: None,
            window_id: None,
            fullscreen,
            output: None,
        }
    }

    fn menu(label: &str) -> Menu {
        Menu {
            items: vec![MenuItem {
                label: label.into(),
                icon: None,
                action: Some(Action::Keys {
                    combo: "ctrl+c".into(),
                }),
                items: vec![],
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            }],
        }
    }

    fn config(src: &str) -> Config {
        Config::from_toml_str(src).expect("config de teste válida")
    }

    #[test]
    fn glob_handles_exact_star_question_and_case() {
        assert!(glob_match("firefox", "firefox"));
        assert!(glob_match("Firefox", "firefox"));
        assert!(!glob_match("firefox", "firefox-esr"));
        assert!(glob_match("steam_app_*", "steam_app_570"));
        assert!(glob_match("steam_app_*", "steam_app_"));
        assert!(!glob_match("steam_app_*", "steam"));
        assert!(glob_match("*.konsole", "org.kde.konsole"));
        assert!(glob_match("org.*.k*e", "org.kde.konsole"));
        assert!(glob_match("gamescope?", "gamescope2"));
        assert!(!glob_match("gamescope?", "gamescope"));
        assert!(glob_match("*", ""));
        assert!(!glob_match("", "x"));
        assert!(glob_match(&"*a".repeat(20), &"a".repeat(40)));
        assert!(!glob_match(&"*a".repeat(20), &"b".repeat(40)));
    }

    #[test]
    fn no_profile_uses_globals_and_enables_gestures() {
        let c = Config::default();
        let e = resolve(&c, &window("firefox", false));
        assert_eq!(e.menu, c.menu);
        assert_eq!(e.buttons, c.buttons);
        assert!(e.gestures_enabled);
        assert_eq!(e.block, None);
        assert_eq!(e.profile, None);
        // Sem janela ativa (app_id vazio): globais, nenhum perfil casa.
        let e = resolve(&c, &WindowInfo::default());
        assert!(e.gestures_enabled);
        assert_eq!(e.profile, None);
    }

    #[test]
    fn first_matching_profile_overrides_menu_and_one_button() {
        let c = config(
            r#"
            [[profiles]]
            name = "terminais"
            apps = ["org.kde.konsole", "*terminal*"]
            buttons = { forward = { type = "disabled" } }
            [[profiles.menu.items]]
            label = "Colar"
            action = { type = "keys", combo = "ctrl+shift+v" }

            [[profiles]]
            apps = ["org.kde.konsole"]
            disabled = true
            "#,
        );
        let e = resolve(&c, &window("org.kde.konsole", false));
        assert_eq!(e.profile, Some(0));
        assert_eq!(c.profiles[0].label(), "terminais");
        assert_eq!(e.menu.items[0].label, "Colar");
        assert_eq!(e.buttons.back, c.buttons.back);
        assert_eq!(e.buttons.forward, ButtonRole::Disabled);
        assert!(e.gestures_enabled);
        let e = resolve(&c, &window("gnome-terminal-server", false));
        assert_eq!(e.profile, Some(0));
    }

    #[test]
    fn profile_without_menu_or_buttons_inherits_globals() {
        let mut c = Config::default();
        c.profiles.push(Profile {
            name: None,
            apps: vec!["kate".into()],
            disabled: false,
            menu: None,
            buttons: Some(ButtonsOverride {
                back: None,
                forward: Some(ButtonRole::dictation(DictationMode::PostProcess)),
            }),
        });
        let e = resolve(&c, &window("kate", false));
        assert_eq!(e.menu, c.menu);
        assert_eq!(e.buttons.back, c.buttons.back);
        assert_eq!(
            e.buttons.forward,
            ButtonRole::dictation(DictationMode::PostProcess)
        );
        assert_eq!(c.profiles[0].label(), "kate");
    }

    #[test]
    fn disabled_profile_blocks_gestures() {
        let c = config("[[profiles]]\napps = [\"krita\"]\ndisabled = true\n");
        let e = resolve(&c, &window("krita", false));
        assert!(!e.gestures_enabled);
        assert_eq!(e.block, Some(Block::ProfileDisabled));
        assert_eq!(e.profile, Some(0));
    }

    #[test]
    fn gestures_stay_on_over_games_and_fullscreen_by_default() {
        let c = Config::default();
        for (app, fullscreen) in [("mpv", true), ("steam_app_570", true), ("gamescope", false)] {
            let e = resolve(&c, &window(app, fullscreen));
            assert!(e.gestures_enabled, "{app}");
            assert_eq!(e.block, None, "{app}");
        }
    }

    #[test]
    fn the_old_bypass_fullscreen_line_no_longer_blocks() {
        // O modelo antigo gravava esta linha em toda configuração nova.
        let c = config("[input]\nbypass_fullscreen = true\n");
        assert!(resolve(&c, &window("mpv", true)).gestures_enabled);
    }

    #[test]
    fn fullscreen_blocks_only_when_asked() {
        let c = config("[input]\ndisable_in_fullscreen = true\n");
        let e = resolve(&c, &window("mpv", true));
        assert_eq!(e.block, Some(Block::Fullscreen));
        assert!(!e.gestures_enabled);
        assert!(resolve(&c, &window("mpv", false)).gestures_enabled);
    }

    #[test]
    fn maximized_window_is_not_fullscreen() {
        // O KWin informa maximizada como fullScreen=false; resolve só confia nisso.
        let e = resolve(&Config::default(), &window("brave-origin-beta", false));
        assert!(e.gestures_enabled);
    }

    #[test]
    fn games_are_blocked_only_when_listed() {
        let c = config("[input]\ngame_apps = [\"*.exe\"]\n");
        assert_eq!(
            resolve(&c, &window("eldenring.exe", false)).block,
            Some(Block::Game)
        );
        assert!(resolve(&c, &window("steam_app_570", false)).gestures_enabled);
    }

    #[test]
    fn excluded_apps_accept_globs_and_profiles_still_apply_their_menu() {
        let mut c = config(
            r#"
            [input]
            disable_in_fullscreen = true
            excluded_apps = ["org.kde.krdc*"]
            [[profiles]]
            apps = ["org.kde.krdc"]
            [[profiles.menu.items]]
            label = "Só aqui"
            action = { type = "keys", combo = "ctrl+c" }
            "#,
        );
        let e = resolve(&c, &window("org.kde.krdc", false));
        assert_eq!(e.block, Some(Block::ExcludedApp));
        assert_eq!(e.menu.items[0].label, "Só aqui");
        // Ordem de precedência do motivo: tela cheia antes de app excluído.
        assert_eq!(
            resolve(&c, &window("org.kde.krdc", true)).block,
            Some(Block::Fullscreen)
        );
        c.profiles[0].menu = Some(menu("outro"));
        assert_eq!(
            resolve(&c, &window("org.kde.krdc", false)).menu.items[0].label,
            "outro"
        );
    }

    #[test]
    fn invalid_profiles_are_reported() {
        let err = Config::from_toml_str("[[profiles]]\napps = []\n").unwrap_err();
        let crate::ConfigError::Invalid(errors) = err else {
            panic!("esperava erro de validação");
        };
        assert!(errors[0].contains("profiles[0].apps vazio"));

        let src = "[[profiles]]\napps = [\"x\"]\ndisabled = true\n\
                   buttons = { back = { type = \"disabled\" } }\n";
        assert!(Config::from_toml_str(src).is_err());

        let src = "[[profiles]]\napps = [\" \"]\n";
        assert!(Config::from_toml_str(src).is_err());

        let src = "[[profiles]]\napps = [\"x\"]\n[[profiles.menu.items]]\nlabel = \"\"\n";
        let crate::ConfigError::Invalid(errors) = Config::from_toml_str(src).unwrap_err() else {
            panic!("esperava erro de validação do menu");
        };
        assert!(errors.iter().all(|e| e.starts_with("profiles[0].")));

        let src = "[[profiles]]\napps = [\"x\"]\nmenus = []\n";
        assert!(matches!(
            Config::from_toml_str(src).unwrap_err(),
            crate::ConfigError::Parse(_)
        ));

        let src = "[input]\ngame_apps = [\"\"]\n";
        assert!(Config::from_toml_str(src).is_err());
    }
}
