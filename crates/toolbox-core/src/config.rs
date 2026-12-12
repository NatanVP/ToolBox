//! Configuração do usuário (`~/.config/toolbox/config.toml`).

use crate::snippets::Snippet;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::action::{Action, DictationMode, WindowSwitcher, is_window_switch_combo};
use crate::clip_history::ClipboardConfig;
use crate::dictation::{DictationConfig, default_dictation_mode};
use crate::event::SideButton;
use crate::menu::{Menu, MenuItem};
pub use crate::pad_mouse::{PadMouseBinding, PadMouseConfig};
use crate::profile::Profile;
use crate::theme::{
    BackdropMode, DEFAULT_THEME, MOTION_SPEED_RANGE, MotionIntensity, MotionSettings, Theme,
    is_valid_motion_speed, is_valid_theme_name,
};

/// Valor que faz a janela acompanhar o tema geral.
pub const FOLLOW_WINDOW_THEME: &str = "seguir";

/// Limites aceitos para o limiar de pressionamento longo, em ms.
pub const LONG_PRESS_RANGE_MS: std::ops::RangeInclusive<u32> = 120..=1500;
/// Faixa do tempo de segurar do controle (`gamepad.long_press_ms`): própria, mais larga.
pub const GAMEPAD_LONG_PRESS_RANGE_MS: std::ops::RangeInclusive<u32> = 150..=2000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Tema visual: um dos prontos ou um arquivo de `~/.config/toolbox/themes/<nome>.toml`.
    /// A existência só é conferida ao resolver ([`crate::theme::ThemeCatalog`]), porque os
    /// temas do usuário ficam fora deste arquivo; tema que não existe cai no padrão, com aviso.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Mostra, ao lado do item em foco no menu, uma frase sobre o que ele faz
    /// ([`MenuItem::description`]).
    #[serde(default = "default_show_descriptions")]
    pub show_descriptions: bool,
    /// Intensidade do movimento do menu: `sem`, `sutil`, `medio` (padrão; `médio` também vale)
    /// ou `exagerado`. Um tema pode sobrescrever com `[motion] intensity`
    /// ([`Config::motion_amplitude`]).
    #[serde(default)]
    pub motion_intensity: MotionIntensity,
    /// Velocidade da animação, de 0,25 a 1,5 (padrão 1,0): divide as durações e os períodos.
    /// Um tema pode sobrescrever com `[motion] speed` ([`Config::time_scale`]).
    #[serde(default = "default_motion_speed")]
    pub motion_speed: f32,
    /// Liga o loop com o menu aberto (`loop` das versões do tema). Um tema pode sobrescrever
    /// com `[motion] loop_on` ([`Config::motion_loop_for`]).
    #[serde(default = "default_motion_loop")]
    pub motion_loop: bool,
    /// Fundo do menu: `disco` (padrão), `anel` ou `pilulas` (`pílulas` também vale). Um tema
    /// pode sobrescrever com `[backdrop] mode` ([`Config::backdrop_mode`]).
    #[serde(default)]
    pub menu_backdrop: BackdropMode,
    /// Respeita o fator de redução de movimento do sistema.
    #[serde(default = "default_respect_reduced_motion")]
    pub respect_reduced_motion: bool,
    #[serde(default)]
    pub input: InputConfig,
    /// Controle (gamepad): abrir o menu radial segurando um botão (`[gamepad]`).
    #[serde(default)]
    pub gamepad: GamepadConfig,
    #[serde(default)]
    pub buttons: ButtonsConfig,
    #[serde(default)]
    pub handy: HandyConfig,
    /// Modos de ditado e provedores de reescrita (D12).
    #[serde(default)]
    pub dictation: DictationConfig,
    /// Histórico de clipboard (`[clipboard]`).
    #[serde(default)]
    pub clipboard: ClipboardConfig,
    #[serde(default = "default_menu")]
    pub menu: Menu,
    /// Menus extras (`[menus.<nome>]`), abertos por um botão com `menu = "<nome>"`. Podem
    /// ficar vazios (menu ainda por montar): o botão então não abre nada.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub menus: BTreeMap<String, Menu>,
    /// Perfis por aplicativo (`[[profiles]]`); o primeiro que casar vence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<Profile>,
    /// Frases prontas (`[[snippets]]`). Sem a chave, valem os exemplos; `snippets = []` fica
    /// sem nenhuma.
    #[serde(default = "default_snippets")]
    pub snippets: Vec<Snippet>,
    /// Texto com IA no texto selecionado (`[text_ai]`).
    #[serde(default)]
    pub text_ai: TextAiConfig,
    /// Janela de configurações (`[settings]`).
    #[serde(default)]
    pub settings: SettingsConfig,
}

/// `[text_ai]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TextAiConfig {
    /// Mostra o antes e o depois num cartão, em vez de substituir a seleção direto.
    pub preview: bool,
}

/// Tema padrão da janela de configurações.
/// "Anotado" existe só na janela: não é um tema do menu radial.
pub const DEFAULT_SETTINGS_WINDOW_THEME: &str = "anotado";

/// `[settings]`: a janela de configurações.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SettingsConfig {
    /// Legado: a janela de configurações tinha visual escolhido aqui. Hoje o visual é fixo
    /// (Adesivo); o valor é lido, guardado e ignorado, qualquer que seja.
    pub window_theme: String,
    /// Atalhos gravados na página Menu, oferecidos em fichas.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shortcuts: Vec<String>,
}

impl Default for SettingsConfig {
    fn default() -> Self {
        Self {
            window_theme: DEFAULT_SETTINGS_WINDOW_THEME.into(),
            shortcuts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct InputConfig {
    /// Limiar entre clique curto e pressionamento longo.
    pub long_press_ms: u32,
    /// Caminho `/dev/input/by-id/...` do mouse. `None` = detectar.
    pub device: Option<String>,
    /// Desliga os gestos quando a janela ativa está em tela cheia. Padrão `false`: o menu
    /// abre por cima de jogos e vídeos.
    pub disable_in_fullscreen: bool,
    /// Chave antiga (`true` gravado pelo modelo em toda configuração nova): ainda é aceita,
    /// mas não vale mais e não é regravada. Quem quer o bloqueio usa `disable_in_fullscreen`.
    #[serde(skip_serializing)]
    pub bypass_fullscreen: Option<bool>,
    /// `app_id`s (resourceClass) em que os gestos ficam desligados. Aceita glob
    /// simples (`*`, `?`), como `profiles.apps`.
    pub excluded_apps: Vec<String>,
    /// Jogos em que os gestos ficam desligados, mesmo fora de tela cheia (janela sem borda).
    /// Globs sobre o `app_id`; vazia por padrão.
    pub game_apps: Vec<String>,
    /// A janela escolhida no seletor segurado (Alt+Tab, Meta+Tab) vai para o monitor onde
    /// está o mouse.
    pub window_to_mouse_monitor: bool,
}

/// Código evdev de `BTN_SELECT` (View/Back/Create/Menos): o gatilho padrão do controle
/// (`docs/research/2026-12-09-controle.md`).
pub const GAMEPAD_DEFAULT_TRIGGER: u16 = 0x13a;
/// Zona morta do analógico, como fração do curso do eixo.
pub const GAMEPAD_DEADZONE_RANGE: std::ops::RangeInclusive<f32> = 0.1..=0.9;

/// `[gamepad]`: leitura do controle via evdev. O modo mouse captura o controle com `EVIOCGRAB`.
/// `block_game` define se o menu radial também pede a captura.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GamepadConfig {
    /// Liga a leitura do controle. Sem controle conectado, nada roda.
    pub enabled: bool,
    /// Código evdev do botão que, segurado pelo tempo de `gamepad.long_press_ms`, abre o menu.
    /// O padrão é `BTN_SELECT` (314); nas configurações o botão é gravado apertando-o, porque
    /// o código muda conforme o driver do controle.
    pub trigger: u16,
    /// Zona morta do analógico (0,1 a 0,9 do curso do eixo).
    pub deadzone: f32,
    /// Manter o menu aberto ao soltar o gatilho: só `A`, o analógico direito, um atalho ou `B`
    /// na raiz encerram. Desligado, soltar sem nada destacado cancela.
    pub stay_open: bool,
    /// Pausar o controle no jogo enquanto o menu do controle está aberto (`EVIOCGRAB` nos
    /// controles abertos, solto ao fechar o menu). Só alcança jogos que leem o evdev: quem lê o
    /// HID bruto (hidraw, SDL HIDAPI) continua recebendo. `false` = a leitura sem grab da leva 4.
    pub block_game: bool,
    /// Quanto segurar o botão-gatilho do controle (ms). Ausente = herda `input.long_press_ms`,
    /// que era o único tempo antes da leva 7; assim as configs antigas não mudam de ritmo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_press_ms: Option<u32>,
    /// Botão que, segurado pelo tempo do controle, abre o seletor de janelas radial (Alt+Tab).
    /// Pode ser o Guide. O estilo (Radial ou Miniaturas) segue o do Alt+Tab do mouse.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub switcher: Option<u16>,
    pub mouse: PadMouseConfig,
}

impl Default for GamepadConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            trigger: GAMEPAD_DEFAULT_TRIGGER,
            deadzone: 0.35,
            stay_open: false,
            block_game: true,
            long_press_ms: None,
            switcher: None,
            mouse: PadMouseConfig::default(),
        }
    }
}

fn default_theme() -> String {
    DEFAULT_THEME.into()
}

fn default_show_descriptions() -> bool {
    true
}

fn default_motion_loop() -> bool {
    true
}

fn default_motion_speed() -> f32 {
    1.0
}

fn default_respect_reduced_motion() -> bool {
    true
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            long_press_ms: 250,
            device: None,
            disable_in_fullscreen: false,
            bypass_fullscreen: None,
            excluded_apps: Vec::new(),
            game_apps: Vec::new(),
            window_to_mouse_monitor: false,
        }
    }
}

/// O que o pressionamento longo de um botão faz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ButtonRole {
    /// Abre o menu radial; soltar sobre um item o escolhe. Sem `menu`, é o principal
    /// (`[menu]`, ou o do perfil); com `menu`, é `[menus.<nome>]`.
    RadialMenu {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        menu: Option<String>,
    },
    /// Faz uma ação, ou aperta um atalho (`keys`), sem abrir menu: uma vez por gesto longo.
    Action { action: Action },
    /// Push-to-talk: grava enquanto o botão estiver pressionado. Sem `mode`, vale o
    /// `dictation.default_mode` em vigor na hora do gesto (veja [`ButtonRole::dictation_mode`]).
    Dictation {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<DictationMode>,
    },
    /// Sem gesto longo: o botão funciona só como o original.
    Disabled,
}

impl ButtonRole {
    /// Ditado com modo explícito.
    pub fn dictation(mode: DictationMode) -> Self {
        ButtonRole::Dictation { mode: Some(mode) }
    }

    /// Modo efetivo de um papel de ditado: o explícito ou, sem ele, `default_mode`.
    /// `None` se o papel não é de ditado.
    pub fn dictation_mode(&self, default_mode: DictationMode) -> Option<DictationMode> {
        match self {
            ButtonRole::Dictation { mode } => Some(mode.unwrap_or(default_mode)),
            _ => None,
        }
    }
}

/// `[buttons]`: papel e tema de cada botão. No arquivo, o tema fica junto do papel, na
/// tabela do botão (`[buttons.back]` com `type = "radial_menu"` e `theme = "cyberpunk"`); em
/// Rust, os papéis continuam em `back`/`forward` e os temas em `theme`. A conversão passa por
/// [`ButtonsFile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "ButtonsFile", into = "ButtonsFile")]
pub struct ButtonsConfig {
    pub back: ButtonRole,
    pub forward: ButtonRole,
    /// Tema por botão: vence o tema geral no menu e na pílula abertos por esse botão; uma
    /// gaveta com tema vence o botão.
    pub theme: ButtonThemes,
    /// Seletor de janelas escolhido para cada botão (só vale com combo de trocar janela).
    pub window_switcher: ButtonWindowSwitchers,
}

impl Default for ButtonsConfig {
    fn default() -> Self {
        Self {
            back: ButtonRole::RadialMenu { menu: None },
            // Sem modo explícito: segue `dictation.default_mode` (`natural`, com IA).
            forward: ButtonRole::Dictation { mode: None },
            theme: ButtonThemes::default(),
            window_switcher: ButtonWindowSwitchers::default(),
        }
    }
}

impl ButtonsConfig {
    /// Tema próprio do botão, se houver.
    pub fn theme_for(&self, button: SideButton) -> Option<&str> {
        match button {
            SideButton::Back => self.theme.back.as_deref(),
            SideButton::Forward => self.theme.forward.as_deref(),
        }
    }

    /// Seletor de janelas em vigor para o botão (padrão: [`WindowSwitcher::Kde`]).
    pub fn window_switcher_for(&self, button: SideButton) -> WindowSwitcher {
        match button {
            SideButton::Back => self.window_switcher.back,
            SideButton::Forward => self.window_switcher.forward,
        }
    }
}

/// Seletor de janelas de cada botão, lido de `window_switcher` na tabela do botão.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ButtonWindowSwitchers {
    pub back: WindowSwitcher,
    pub forward: WindowSwitcher,
}

/// Tema de cada botão, lido de `theme` na tabela do botão.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ButtonThemes {
    pub back: Option<String>,
    pub forward: Option<String>,
}

/// Formato de `[buttons]` no arquivo: cada botão é um [`ButtonEntry`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct ButtonsFile {
    back: ButtonEntry,
    forward: ButtonEntry,
}

impl Default for ButtonsFile {
    fn default() -> Self {
        ButtonsConfig::default().into()
    }
}

/// Tabela de um botão: o papel (`type` e seus campos) mais o `theme` e o `window_switcher`
/// opcionais. O papel vem achatado para que os arquivos antigos continuem iguais.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ButtonEntry {
    #[serde(flatten)]
    role: ButtonRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<String>,
    #[serde(default, skip_serializing_if = "WindowSwitcher::is_default")]
    window_switcher: WindowSwitcher,
}

impl From<ButtonsFile> for ButtonsConfig {
    fn from(file: ButtonsFile) -> Self {
        Self {
            back: file.back.role,
            forward: file.forward.role,
            theme: ButtonThemes {
                back: file.back.theme,
                forward: file.forward.theme,
            },
            window_switcher: ButtonWindowSwitchers {
                back: file.back.window_switcher,
                forward: file.forward.window_switcher,
            },
        }
    }
}

impl From<ButtonsConfig> for ButtonsFile {
    fn from(config: ButtonsConfig) -> Self {
        Self {
            back: ButtonEntry {
                role: config.back,
                theme: config.theme.back,
                window_switcher: config.window_switcher.back,
            },
            forward: ButtonEntry {
                role: config.forward,
                theme: config.theme.forward,
                window_switcher: config.window_switcher.forward,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HandyConfig {
    /// Executável do Handy.
    pub binary: String,
}

impl Default for HandyConfig {
    fn default() -> Self {
        Self {
            binary: "handy".into(),
        }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Parse(toml::de::Error),
    Invalid(Vec<String>),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Parse(e) => write!(f, "config.toml inválido: {e}"),
            ConfigError::Invalid(errors) => {
                write!(f, "config.toml com {} problema(s): ", errors.len())?;
                f.write_str(&errors.join("; "))
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// As duas frases de exemplo.
pub fn default_snippets() -> Vec<Snippet> {
    [
        ("Data de hoje", "{data}"),
        ("Assinatura", "Atenciosamente,\n{perguntar:Seu nome}"),
    ]
    .map(|(name, text)| Snippet {
        name: name.into(),
        text: text.into(),
    })
    .into()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            input: InputConfig::default(),
            gamepad: GamepadConfig::default(),
            buttons: ButtonsConfig::default(),
            handy: HandyConfig::default(),
            dictation: DictationConfig::default(),
            clipboard: ClipboardConfig::default(),
            menu: default_menu(),
            menus: BTreeMap::new(),
            theme: default_theme(),
            show_descriptions: default_show_descriptions(),
            motion_intensity: MotionIntensity::default(),
            motion_speed: default_motion_speed(),
            motion_loop: default_motion_loop(),
            menu_backdrop: BackdropMode::default(),
            respect_reduced_motion: default_respect_reduced_motion(),
            profiles: Vec::new(),
            snippets: default_snippets(),
            text_ai: TextAiConfig::default(),
            settings: SettingsConfig::default(),
        }
    }
}

impl Config {
    /// Intensidade que vale para `theme`: a do tema, se ele declarar uma, senão a global.
    fn motion_intensity_for(&self, theme: &Theme) -> MotionIntensity {
        MotionIntensity::effective(self.motion_intensity, theme.motion.intensity)
    }

    /// Modo do fundo do menu para `theme`: o do tema, se ele declarar um, senão o global.
    pub fn backdrop_mode(&self, theme: &Theme) -> BackdropMode {
        theme.backdrop.mode.unwrap_or(self.menu_backdrop)
    }

    /// Velocidade da animação para `theme`: a do tema, se ele declarar uma, senão a global.
    /// Os dois valores são validados ao ler; montados em código, um valor inválido do tema
    /// cede à global e, se ela também for inválida, vale 1,0.
    pub fn motion_speed_for(&self, theme: &Theme) -> f32 {
        theme
            .motion
            .speed
            .into_iter()
            .chain([self.motion_speed])
            .find(|v| is_valid_motion_speed(*v))
            .unwrap_or_else(default_motion_speed)
    }

    /// Loop com o menu aberto para `theme`: o do tema, se ele declarar um, senão o global.
    pub fn motion_loop_for(&self, theme: &Theme) -> bool {
        theme.motion.loop_on.unwrap_or(self.motion_loop)
    }

    /// Escala do tempo da animação para `theme`: multiplica durações e períodos. `0,0` quando
    /// a intensidade efetiva é `Sem` (tudo no estado final); senão, `1 / velocidade`.
    pub fn time_scale(&self, theme: &Theme) -> f32 {
        if self.motion_intensity_for(theme) == MotionIntensity::Sem {
            0.0
        } else {
            1.0 / self.motion_speed_for(theme)
        }
    }

    /// Amplitude do movimento para `theme` ([`MotionIntensity::amplitude`] da intensidade
    /// efetiva).
    pub fn motion_amplitude(&self, theme: &Theme) -> f32 {
        self.motion_intensity_for(theme).amplitude()
    }

    /// Tempo, amplitude e loop que valem para `theme`, juntos (sem o "Reduzir movimento" do
    /// sistema, que fica com quem integra).
    pub fn motion_settings(&self, theme: &Theme) -> MotionSettings {
        MotionSettings {
            time_scale: self.time_scale(theme),
            amplitude: self.motion_amplitude(theme),
            loop_on: self.motion_loop_for(theme),
        }
    }

    pub fn from_toml_str(s: &str) -> Result<Self, ConfigError> {
        let config: Config = toml::from_str(s).map_err(ConfigError::Parse)?;
        config.validate().map_err(ConfigError::Invalid)?;
        Ok(config)
    }

    /// O botão do Alt+Tab não pode ser o gatilho do menu, A, B, o liga/desliga do mouse, um
    /// botão da tabela do modo mouse nem o atalho de um item de menu.
    fn validate_switcher(&self, errors: &mut Vec<String>) {
        let Some(code) = self.gamepad.switcher else {
            return;
        };
        let g = &self.gamepad;
        if code == g.trigger {
            errors.push("gamepad.switcher: é o gatilho do menu (`gamepad.trigger`)".into());
        }
        if matches!(code, 0x130 | 0x131) {
            errors.push("gamepad.switcher: A e B são do menu".into());
        }
        // As direções digitais viram o D-pad antes do gesto longo: nunca abririam o seletor.
        if (0x220..=0x223).contains(&code) {
            errors.push("gamepad.switcher: as direções do D-pad não abrem o seletor".into());
        }
        if g.mouse.toggle == Some(code) {
            errors.push("gamepad.switcher: é o botão que liga o modo mouse".into());
        }
        if g.mouse.buttons.contains_key(&code) {
            errors.push(format!(
                "gamepad.switcher: o botão {code} também está em `gamepad.mouse.buttons`"
            ));
        }
        let profile_menus = self.profiles.iter().filter_map(|p| p.menu.as_ref());
        for menu in std::iter::once(&self.menu)
            .chain(self.menus.values())
            .chain(profile_menus)
        {
            for label in menu.items_with_pad_button(code) {
                errors.push(format!(
                    "gamepad.switcher: o item `{label}` usa o botão {code} como atalho"
                ));
            }
        }
    }

    /// Tempo de segurar do controle: o próprio (`gamepad.long_press_ms`) ou, sem ele, o do mouse.
    pub fn pad_long_press_ms(&self) -> u32 {
        self.gamepad.long_press_ms.unwrap_or_else(|| {
            // Herdado do mouse, mas sempre dentro da faixa do controle.
            self.input.long_press_ms.clamp(
                *GAMEPAD_LONG_PRESS_RANGE_MS.start(),
                *GAMEPAD_LONG_PRESS_RANGE_MS.end(),
            )
        })
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = crate::snippets::validate(&self.snippets);
        if let Some(ms) = self.gamepad.long_press_ms
            && !GAMEPAD_LONG_PRESS_RANGE_MS.contains(&ms)
        {
            errors.push(format!(
                "gamepad.long_press_ms = {ms} fora de {}..={}",
                GAMEPAD_LONG_PRESS_RANGE_MS.start(),
                GAMEPAD_LONG_PRESS_RANGE_MS.end()
            ));
        }
        if !LONG_PRESS_RANGE_MS.contains(&self.input.long_press_ms) {
            errors.push(format!(
                "input.long_press_ms = {} fora de {}..={}",
                self.input.long_press_ms,
                LONG_PRESS_RANGE_MS.start(),
                LONG_PRESS_RANGE_MS.end()
            ));
        }
        self.validate_switcher(&mut errors);
        if !GAMEPAD_DEADZONE_RANGE.contains(&self.gamepad.deadzone) {
            errors.push(format!(
                "gamepad.deadzone = {} fora de {}..={}",
                self.gamepad.deadzone,
                GAMEPAD_DEADZONE_RANGE.start(),
                GAMEPAD_DEADZONE_RANGE.end()
            ));
        }
        self.gamepad
            .mouse
            .validate(self.gamepad.trigger, &mut errors);
        if !is_valid_motion_speed(self.motion_speed) {
            errors.push(format!(
                "motion_speed = {} fora de {}..={}",
                self.motion_speed,
                MOTION_SPEED_RANGE.start(),
                MOTION_SPEED_RANGE.end()
            ));
        }
        if self.handy.binary.trim().is_empty() {
            errors.push("handy.binary vazio".into());
        }
        if !is_valid_theme_name(&self.theme) {
            errors.push(format!(
                "theme = \"{}\" inválido: use o nome do arquivo do tema, com letras minúsculas, dígitos, - e _",
                self.theme
            ));
        }
        for (field, theme) in [
            ("buttons.back.theme", &self.buttons.theme.back),
            ("buttons.forward.theme", &self.buttons.theme.forward),
        ] {
            if let Some(theme) = theme
                && !is_valid_theme_name(theme)
            {
                errors.push(format!(
                    "{field} = \"{theme}\" inválido: use letras minúsculas, dígitos, - e _"
                ));
            }
        }
        if let Err(menu_errors) = self.menu.validate() {
            errors.extend(menu_errors);
        }
        for (name, menu) in &self.menus {
            if !menu.items.is_empty()
                && let Err(menu_errors) = menu.validate()
            {
                // O validador chama o menu de `menu`; aqui o campo é `menus.<nome>`.
                errors.extend(
                    menu_errors
                        .into_iter()
                        .map(|e| format!("menus.{name}{}", e.strip_prefix("menu").unwrap_or(&e))),
                );
            }
        }
        // O botão que abre o menu não vale como atalho de item (o gesto o descarta).
        let trigger = self.gamepad.trigger;
        let profile_menus = self
            .profiles
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.menu.as_ref().map(|m| (format!("profiles[{i}].menu"), m)));
        let all_menus = std::iter::once(("menu".to_owned(), &self.menu))
            .chain(self.menus.iter().map(|(n, m)| (format!("menus.{n}"), m)))
            .chain(profile_menus);
        for (field, menu) in all_menus {
            for label in menu.items_with_pad_button(trigger) {
                errors.push(format!(
                    "{field}: o item `{label}` usa como atalho o botão {trigger}, que é o gatilho do controle (`gamepad.trigger`)"
                ));
            }
            // O botão de liga/desliga do modo mouse é consumido antes do menu.
            if let Some(toggle) = self.gamepad.mouse.toggle {
                for label in menu.items_with_pad_button(toggle) {
                    errors.push(format!(
                        "{field}: o item `{label}` usa como atalho o botão {toggle}, que liga e desliga o modo mouse (`gamepad.mouse.toggle`)"
                    ));
                }
            }
        }
        for (field, patterns) in [
            ("input.excluded_apps", &self.input.excluded_apps),
            ("input.game_apps", &self.input.game_apps),
        ] {
            if patterns.iter().any(|pattern| pattern.trim().is_empty()) {
                errors.push(format!("{field} com padrão vazio"));
            }
        }
        for (index, profile) in self.profiles.iter().enumerate() {
            profile.validate(index, &mut errors);
        }
        self.dictation.validate(&mut errors);
        self.clipboard.validate(&mut errors);
        self.check_dictation_modes(&mut errors);
        self.check_button_roles(&mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

impl Config {
    /// Tema de um nível do menu aberto por `button`: gaveta mais funda com tema, depois o
    /// tema do botão, depois o geral ([`crate::menu::effective_theme`]). `menu` é o menu em
    /// vigor (o do perfil, se houver).
    pub fn effective_theme<'a>(
        &'a self,
        menu: &'a Menu,
        drawer_path: &[usize],
        button: SideButton,
    ) -> &'a str {
        crate::menu::effective_theme(
            menu,
            drawer_path,
            self.buttons.theme_for(button),
            &self.theme,
        )
    }

    /// Tema da janela do histórico: `clipboard.theme` ou, vazio, o geral.
    pub fn clipboard_theme(&self) -> &str {
        if self.clipboard.theme.is_empty() {
            &self.theme
        } else {
            &self.clipboard.theme
        }
    }

    /// Todo nome de tema citado no arquivo, com o campo onde aparece, na ordem do arquivo
    /// (geral, botões, histórico, gavetas do menu e dos perfis). O núcleo só
    /// valida o formato; o daemon usa esta lista para avisar de tema que não existe.
    pub fn referenced_themes(&self) -> Vec<(String, &str)> {
        let mut out = vec![("theme".to_owned(), self.theme.as_str())];
        for (field, theme) in [
            ("buttons.back.theme", &self.buttons.theme.back),
            ("buttons.forward.theme", &self.buttons.theme.forward),
        ] {
            if let Some(theme) = theme {
                out.push((field.to_owned(), theme.as_str()));
            }
        }
        if !self.clipboard.theme.is_empty() {
            out.push(("clipboard.theme".to_owned(), self.clipboard.theme.as_str()));
        }
        // `settings.window_theme` é legado (a janela tem visual fixo): não é referência.
        drawer_themes(&self.menu.items, "menu", &mut out);
        for (name, menu) in &self.menus {
            drawer_themes(&menu.items, &format!("menus.{name}"), &mut out);
        }
        for (index, profile) in self.profiles.iter().enumerate() {
            if let Some(menu) = &profile.menu {
                drawer_themes(&menu.items, &format!("profiles[{index}].menu"), &mut out);
            }
        }
        out
    }

    /// Remove as referências ao tema apagado, restaurando a herança.
    pub fn forget_theme(&mut self, name: &str) {
        fn clear(items: &mut [MenuItem], name: &str) {
            for item in items {
                if item.theme.as_deref() == Some(name) {
                    item.theme = None;
                }
                clear(&mut item.items, name);
            }
        }
        if self.theme == name {
            self.theme = DEFAULT_THEME.into();
        }
        for theme in [
            &mut self.buttons.theme.back,
            &mut self.buttons.theme.forward,
        ] {
            if theme.as_deref() == Some(name) {
                *theme = None;
            }
        }
        if self.clipboard.theme == name {
            self.clipboard.theme.clear();
        }
        clear(&mut self.menu.items, name);
        for menu in self.menus.values_mut() {
            clear(&mut menu.items, name);
        }
        for profile in &mut self.profiles {
            if let Some(menu) = &mut profile.menu {
                clear(&mut menu.items, name);
            }
        }
    }

    /// Todo modo citado por botão, menu ou perfil precisa existir em `[dictation]`.
    fn check_dictation_modes(&self, errors: &mut Vec<String>) {
        for (field, role) in self.button_roles() {
            if let ButtonRole::Dictation { mode: Some(mode) }
            | ButtonRole::Action {
                action: Action::Dictation { mode },
            } = role
            {
                self.dictation.check_mode(*mode, &field, errors);
            }
        }
        for (name, menu) in &self.menus {
            self.check_menu_modes(&menu.items, &format!("menus.{name}"), errors);
        }
        self.check_menu_modes(&self.menu.items, "menu", errors);
        for (index, profile) in self.profiles.iter().enumerate() {
            if let Some(menu) = &profile.menu {
                self.check_menu_modes(&menu.items, &format!("profiles[{index}].menu"), errors);
            }
        }
    }

    /// Todo papel de botão do arquivo, global e dos perfis, com o campo onde está.
    fn button_roles(&self) -> Vec<(String, &ButtonRole)> {
        let mut roles = vec![
            ("buttons.back".to_owned(), &self.buttons.back),
            ("buttons.forward".to_owned(), &self.buttons.forward),
        ];
        for (index, profile) in self.profiles.iter().enumerate() {
            if let Some(buttons) = &profile.buttons {
                for (name, role) in [("back", &buttons.back), ("forward", &buttons.forward)] {
                    if let Some(role) = role {
                        roles.push((format!("profiles[{index}].buttons.{name}"), role));
                    }
                }
            }
        }
        roles
    }

    /// Menu citado precisa existir; ação de botão precisa ser válida; `window_switcher = "radial"`
    /// só vale com um combo de trocar janela (como `Alt+Tab` ou `Meta+Tab`).
    fn check_button_roles(&self, errors: &mut Vec<String>) {
        for (field, role) in self.button_roles() {
            match role {
                ButtonRole::RadialMenu { menu: Some(name) } if !self.menus.contains_key(name) => {
                    errors.push(format!("{field}.menu = \"{name}\": não há [menus.{name}]"));
                }
                ButtonRole::Action { action } => {
                    if let Err(e) = action.validate() {
                        errors.push(format!("{field}.action: {e}"));
                    }
                }
                _ => {}
            }
        }
        for (name, role, switcher) in [
            (
                "back",
                &self.buttons.back,
                self.buttons.window_switcher.back,
            ),
            (
                "forward",
                &self.buttons.forward,
                self.buttons.window_switcher.forward,
            ),
        ] {
            if switcher.is_radial() {
                let window_switch = matches!(
                    role,
                    ButtonRole::Action {
                        action: Action::Keys { combo }
                    } if is_window_switch_combo(combo)
                );
                if !window_switch {
                    errors.push(format!(
                        "buttons.{name}.window_switcher = \"{}\" só vale para atalho de trocar janela (ex.: Alt+Tab)", switcher.id()
                    ));
                }
            }
        }
    }

    fn check_menu_modes(&self, items: &[MenuItem], field: &str, errors: &mut Vec<String>) {
        for item in items {
            if let Some(Action::Dictation { mode }) = &item.action {
                self.dictation
                    .check_mode(*mode, &format!("{field} `{}`", item.label), errors);
            }
            self.check_menu_modes(&item.items, field, errors);
        }
    }
}

/// Temas das gavetas, em profundidade, com o rótulo de cada uma no campo.
fn drawer_themes<'a>(items: &'a [MenuItem], field: &str, out: &mut Vec<(String, &'a str)>) {
    for item in items {
        if let Some(theme) = &item.theme {
            out.push((format!("{field} `{}`", item.label), theme.as_str()));
        }
        drawer_themes(&item.items, field, out);
    }
}

fn item(label: &str, icon: &str, action: Action) -> MenuItem {
    MenuItem {
        label: label.into(),
        icon: Some(icon.into()),
        action: Some(action),
        items: vec![],
        description: None,
        theme: None,
        highlight: None,
        key: None,
        pad_button: None,
    }
}

/// Submenu "Ditado": só duas escolhas no primeiro nível. "Com IA" dita no modo de IA padrão
/// (`natural`); "Sem IA" cola o texto do Handy sem reescrita (`raw`). Os outros modos de IA
/// (clean, profissional, conciso, programação, tópicos, prompt) continuam no botão, nos perfis e
/// no `ctl dictate`, e o `default_config.toml` mostra como trocar "Com IA" por um submenu com eles.
fn dictation_menu() -> MenuItem {
    let ai = default_dictation_mode();
    MenuItem {
        label: "Ditado".into(),
        icon: Some("audio-input-microphone".into()),
        action: None,
        items: vec![
            item(
                "Com IA",
                "tools-check-spelling",
                Action::Dictation { mode: ai },
            ),
            item(
                "Sem IA",
                "text-plain",
                Action::Dictation {
                    mode: DictationMode::Plain,
                },
            ),
        ],
        description: None,
        theme: None,
        highlight: None,
        key: None,
        pad_button: None,
    }
}

/// Gaveta "Editar": copiar, colar e excluir a seleção. Fica numa gaveta porque a raiz aceita
/// no máximo [`crate::menu::MAX_ITEMS_PER_LEVEL`] itens.
fn edit_menu() -> MenuItem {
    let keys = |label: &str, icon: &str, combo: &str| {
        item(
            label,
            icon,
            Action::Keys {
                combo: combo.into(),
            },
        )
    };
    MenuItem {
        label: "Editar".into(),
        icon: Some("edit-entry".into()),
        action: None,
        items: vec![
            keys("Copiar", "edit-copy", "ctrl+c"),
            keys("Colar", "edit-paste", "ctrl+v"),
            keys("Excluir", "edit-delete", "delete"),
        ],
        description: None,
        theme: None,
        highlight: None,
        key: None,
        pad_button: None,
    }
}

/// Menu inicial, usado quando não há `[menu]` na configuração.
pub fn default_menu() -> Menu {
    Menu {
        items: vec![
            dictation_menu(),
            edit_menu(),
            MenuItem {
                label: "Apps".into(),
                icon: Some("applications-other".into()),
                action: None,
                items: vec![
                    item(
                        "Terminal",
                        "utilities-terminal",
                        Action::Launch {
                            command: vec!["konsole".into()],
                        },
                    ),
                    item(
                        "Arquivos",
                        "system-file-manager",
                        Action::Launch {
                            command: vec!["dolphin".into()],
                        },
                    ),
                    item(
                        "Configurações",
                        "preferences-system",
                        Action::Launch {
                            command: vec!["toolbox-settings".into()],
                        },
                    ),
                ],
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            },
        ],
    }
}

/// Tabela do arquivo de "Testar na tela" com as preferências globais em edição: o menu de
/// teste usa o que a prévia mostra, não o que o daemon tem salvo.
pub const TEST_PREFERENCES_TABLE: &str = "test_preferences";

/// As preferências globais de movimento e fundo, levadas ao daemon pelo "Testar na tela".
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionPreferences {
    pub motion_speed: f32,
    pub motion_intensity: MotionIntensity,
    pub motion_loop: bool,
    pub menu_backdrop: BackdropMode,
    pub respect_reduced_motion: bool,
}

impl Config {
    /// As preferências de movimento e fundo desta configuração.
    pub fn motion_preferences(&self) -> MotionPreferences {
        MotionPreferences {
            motion_speed: self.motion_speed,
            motion_intensity: self.motion_intensity,
            motion_loop: self.motion_loop,
            menu_backdrop: self.menu_backdrop,
            respect_reduced_motion: self.respect_reduced_motion,
        }
    }

    /// Esta configuração com as preferências `prefs` no lugar das dela.
    pub fn with_motion_preferences(&self, prefs: &MotionPreferences) -> Config {
        let mut config = self.clone();
        config.motion_speed = prefs.motion_speed;
        config.motion_intensity = prefs.motion_intensity;
        config.motion_loop = prefs.motion_loop;
        config.menu_backdrop = prefs.menu_backdrop;
        config.respect_reduced_motion = prefs.respect_reduced_motion;
        config
    }
}

/// O arquivo do "Testar na tela": o tema (`theme_source`) com a tabela
/// [`TEST_PREFERENCES_TABLE`].
pub fn join_test_theme(theme_source: &str, prefs: &MotionPreferences) -> Result<String, String> {
    let mut table: toml::Table =
        toml::from_str(theme_source).map_err(|_| "tema inválido".to_owned())?;
    let prefs = toml::Value::try_from(prefs).map_err(|_| "preferências inválidas".to_owned())?;
    table.insert(TEST_PREFERENCES_TABLE.into(), prefs);
    toml::to_string_pretty(&table).map_err(|_| "tema inválido".to_owned())
}

/// Separa o arquivo do "Testar na tela" no tema e nas preferências. Sem a tabela (arquivo de
/// uma versão anterior), `None`: valem as do daemon. Um texto que nem é TOML volta inteiro,
/// para o leitor de temas dar o erro dele.
pub fn split_test_theme(source: &str) -> Result<(String, Option<MotionPreferences>), String> {
    let Ok(mut table) = toml::from_str::<toml::Table>(source) else {
        return Ok((source.to_owned(), None));
    };
    let Some(prefs) = table.remove(TEST_PREFERENCES_TABLE) else {
        return Ok((source.to_owned(), None));
    };
    let prefs: MotionPreferences = prefs
        .try_into()
        .map_err(|_| "preferências do teste inválidas".to_owned())?;
    if !is_valid_motion_speed(prefs.motion_speed) {
        return Err("velocidade do teste fora de 0,25 a 1,5".into());
    }
    let theme = toml::to_string_pretty(&table).map_err(|_| "tema inválido".to_owned())?;
    Ok((theme, Some(prefs)))
}

/// Maior `AnimationDurationFactor` aceito: acima disso o menu demoraria demais para abrir.
const MAX_KDE_ANIMATION_FACTOR: f32 = 4.0;

/// `AnimationDurationFactor` do grupo `[KDE]` de um `kdeglobals`, linha a linha: o
/// "Reduzir movimento" do Plasma. 0 desliga a animação; 1 é a velocidade normal; 0,5 metade
/// do tempo. Como no KConfig, vale a última ocorrência da chave (o arquivo pode ter mais de
/// um grupo `[KDE]`). `None`: sem a chave ou com um valor inválido nessa última ocorrência
/// (vale 1). Nada do arquivo é guardado nem registrado.
pub fn kde_animation_factor<I, S>(lines: I) -> Option<f32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut in_kde = false;
    let mut found = None;
    for line in lines {
        let line = line.as_ref().trim();
        if line.starts_with('[') {
            // `[KDE]`, também com marcadores como `[KDE][$i]`.
            in_kde = line == "[KDE]" || line.starts_with("[KDE][");
            continue;
        }
        if !in_kde {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        // A chave pode trazer marcadores (`AnimationDurationFactor[$i]`).
        let key = key.split('[').next().unwrap_or("").trim();
        if key == "AnimationDurationFactor" {
            found = Some(
                value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|f| f.is_finite() && *f >= 0.0)
                    .map(|f| f.min(MAX_KDE_ANIMATION_FACTOR)),
            );
        }
    }
    found.flatten()
}

#[cfg(test)]
mod test_preferences_tests {
    use super::*;

    #[test]
    fn test_theme_file_carries_the_preferences_being_edited() {
        let config = Config {
            motion_speed: 0.5,
            motion_intensity: MotionIntensity::Exagerado,
            motion_loop: false,
            menu_backdrop: BackdropMode::Pilulas,
            respect_reduced_motion: false,
            ..Config::default()
        };
        let prefs = config.motion_preferences();
        let theme = "base = \"toolbox\"\ntitle = \"Teste\"\n\n[motion]\npack = \"b\"\n";
        let file = join_test_theme(theme, &prefs).unwrap();
        let (back, read) = split_test_theme(&file).unwrap();
        assert_eq!(read, Some(prefs));
        let back: toml::Table = toml::from_str(&back).unwrap();
        assert_eq!(back, toml::from_str::<toml::Table>(theme).unwrap());
        // O daemon aplica sobre a configuração salva só o que veio no arquivo.
        let saved = Config::default();
        let applied = saved.with_motion_preferences(&prefs);
        assert_eq!(applied.motion_preferences(), prefs);
        assert_eq!(applied.menu, saved.menu);
    }

    #[test]
    fn old_test_files_and_bad_preferences() {
        // Arquivo sem a tabela (configurações antigas): só o tema, sem preferências.
        let (theme, prefs) = split_test_theme("base = \"toolbox\"\n").unwrap();
        assert_eq!(prefs, None);
        assert!(theme.contains("toolbox"));
        // Tabela malformada ou com velocidade fora da faixa: recusada.
        assert!(split_test_theme("[test_preferences]\nmotion_speed = \"x\"\n").is_err());
        let bad = "[test_preferences]\nmotion_speed = 9.0\nmotion_intensity = \"medio\"\nmotion_loop = true\nmenu_backdrop = \"disco\"\nrespect_reduced_motion = true\n";
        assert!(split_test_theme(bad).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{BackdropMode, VariantLetter};

    #[test]
    fn default_config_is_valid() {
        assert!(Config::default().validate().is_ok());
    }

    #[test]
    fn gamepad_defaults_to_select_trigger_and_is_validated() {
        let c = Config::from_toml_str("").expect("vazio é válido");
        assert!(c.gamepad.enabled);
        assert_eq!(c.gamepad.trigger, 0x13a);
        let c = Config::from_toml_str("[gamepad]\nenabled = false\ntrigger = 289\ndeadzone = 0.5")
            .expect("válido");
        assert!(!c.gamepad.enabled);
        assert_eq!((c.gamepad.trigger, c.gamepad.deadzone), (289, 0.5));
        for bad in ["0.0", "0.95", "-1.0"] {
            let c = Config::from_toml_str(&format!("[gamepad]\ndeadzone = {bad}"));
            assert!(
                c.is_err() || c.is_ok_and(|c| c.validate().is_err()),
                "deadzone {bad} deveria ser recusada"
            );
        }
        assert!(Config::from_toml_str("[gamepad]\nmystery = 1").is_err());
        assert!(!c.gamepad.stay_open, "padrão desligado");
        let c = Config::from_toml_str("[gamepad]\nstay_open = true").expect("válido");
        assert!(c.gamepad.stay_open);
    }

    #[test]
    fn a_menu_item_cannot_use_the_gamepad_trigger_as_its_shortcut() {
        let menu = |button: u16| {
            format!(
                "[[menu.items]]\nlabel = \"Copiar\"\npad_button = {button}\n\
                 action = {{ type = \"keys\", combo = \"ctrl+c\" }}\n"
            )
        };
        // Start (315) como atalho, com o gatilho padrão (Select): vale.
        assert!(Config::from_toml_str(&menu(315)).is_ok());
        // Start como gatilho E como atalho: recusado, nos dois sentidos de edição.
        let both = format!("[gamepad]\ntrigger = 315\n{}", menu(315));
        let err = Config::from_toml_str(&both).expect_err("conflito");
        assert!(err.to_string().contains("gatilho"), "{err}");
        // Trocar só o gatilho para o botão que um item já usa também é recusado.
        let swapped = format!("[gamepad]\ntrigger = 307\n{}", menu(307));
        assert!(Config::from_toml_str(&swapped).is_err());
        // Menus por botão e dentro de gavetas contam também.
        let drawer = "[gamepad]\ntrigger = 315\n[[menus.back.items]]\nlabel = \"G\"\n\
            [[menus.back.items.items]]\nlabel = \"X\"\npad_button = 315\n\
            action = { type = \"keys\", combo = \"ctrl+c\" }\n";
        let err = Config::from_toml_str(drawer).expect_err("conflito numa gaveta");
        assert!(err.to_string().contains("menus.back"), "{err}");
    }

    #[test]
    fn gamepad_mouse_config_roundtrips_numeric_button_bindings() {
        let input = "[gamepad.mouse]\ntoggle = 315\npointer_speed = 200\nscroll_speed = 4.0\n\
                     [gamepad.mouse.buttons]\n307 = { type = 'nothing' }";
        let config = Config::from_toml_str(input).expect("configuração do modo mouse");
        let encoded = toml::to_string(&config).expect("serializa os códigos numéricos");
        assert_eq!(Config::from_toml_str(&encoded).unwrap(), config);
    }

    #[test]
    fn gamepad_mouse_rejects_reserved_buttons_and_speeds() {
        for input in [
            "[gamepad.mouse]\ntoggle = 304",
            "[gamepad.mouse]\ntoggle = 305",
            "[gamepad.mouse]\ntoggle = 314",
            "[gamepad.mouse]\npointer_speed = 4001",
            "[gamepad.mouse]\nscroll_speed = 0.24",
            "[gamepad.mouse.buttons]\n312 = { type = 'key', combo = 'enter' }",
            "[gamepad.mouse]\ntoggle = 315\n[gamepad.mouse.buttons]\n315 = { type = 'key', combo = 'enter' }",
        ] {
            let error = Config::from_toml_str(input).unwrap_err();
            assert!(matches!(error, ConfigError::Invalid(_)), "{input}: {error}");
        }
    }

    #[test]
    fn a_gamepad_button_is_unique_per_menu_but_menus_are_independent() {
        let item = |label: &str, button: u16| {
            format!(
                "label = \"{label}\"\npad_button = {button}\n\
                 action = {{ type = \"keys\", combo = \"ctrl+c\" }}\n"
            )
        };
        let drawer = |name: &str, label: &str| {
            format!(
                "[[{name}.items]]\nlabel = \"Gaveta\"\n[[{name}.items.items]]\n{}",
                item(label, 307)
            )
        };
        // Mesmo botão na raiz e dentro de uma gaveta do mesmo menu: recusado, citando os dois.
        let same = format!(
            "[[menu.items]]\n{}{}",
            item("Raiz", 307),
            drawer("menu", "Fundo")
        );
        let err = Config::from_toml_str(&same).expect_err("conflito");
        let text = err.to_string();
        assert!(
            text.contains("`Raiz`") && text.contains("`Fundo`"),
            "{text}"
        );
        // O mesmo botão em menus distintos (principal e por botão) vale.
        let apart = format!(
            "[[menu.items]]\n{}[[menus.back.items]]\n{}",
            item("Raiz", 307),
            item("Voltar", 307)
        );
        assert!(Config::from_toml_str(&apart).is_ok());
    }

    #[test]
    fn gamepad_mouse_toggle_cannot_be_a_menu_shortcut_in_any_menu() {
        let item =
            "label = \"X\"\npad_button = 315\naction = { type = \"keys\", combo = \"ctrl+c\" }\n";
        for input in [
            format!("[gamepad.mouse]\ntoggle = 315\n[[menu.items]]\n{item}"),
            format!("[gamepad.mouse]\ntoggle = 315\n[[menus.extra.items]]\n{item}"),
            format!(
                "[gamepad.mouse]\ntoggle = 315\n[[profiles]]\nname = \"p\"\napps = [\"a\"]\n[[profiles.menu.items]]\n{item}"
            ),
        ] {
            let error = Config::from_toml_str(&input).unwrap_err().to_string();
            assert!(error.contains("gamepad.mouse.toggle"), "{input}: {error}");
        }
    }

    #[test]
    fn gamepad_mouse_button_cannot_be_the_menu_trigger() {
        let error = Config::from_toml_str(
            "[gamepad.mouse.buttons]\n314 = { type = 'key', combo = 'enter' }",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("gatilho"), "{error}");
    }

    #[test]
    fn gamepad_block_game_is_on_by_default_and_can_be_turned_off() {
        let c = Config::from_toml_str("").expect("vazio é válido");
        assert!(c.gamepad.block_game);
        let c = Config::from_toml_str("[gamepad]\nblock_game = false").expect("válido");
        assert!(!c.gamepad.block_game);
        // Gravar e ler de volta mantém o valor.
        let back = Config::from_toml_str(&toml::to_string(&c).expect("serializa")).expect("lê");
        assert!(!back.gamepad.block_game);
    }

    #[test]
    fn gamepad_hold_time_is_its_own_and_inherits_the_mouse_one() {
        // Config antiga, sem o campo: herda o tempo do mouse.
        let c = Config::from_toml_str("[input]\nlong_press_ms = 400").expect("válido");
        assert_eq!(
            (c.gamepad.long_press_ms, c.pad_long_press_ms()),
            (None, 400)
        );
        // Próprio: independe do mouse.
        let c =
            Config::from_toml_str("[input]\nlong_press_ms = 400\n[gamepad]\nlong_press_ms = 900")
                .expect("válido");
        assert_eq!((c.input.long_press_ms, c.pad_long_press_ms()), (400, 900));
        // Faixa própria do controle: 150 a 2000 (a do mouse é 120 a 1500).
        for good in [150, 1750, 2000] {
            let c = Config::from_toml_str(&format!("[gamepad]\nlong_press_ms = {good}"));
            assert_eq!(c.expect("válido").pad_long_press_ms(), good);
        }
        for bad in [10, 130, 149, 2001, 5000] {
            let c = Config::from_toml_str(&format!("[gamepad]\nlong_press_ms = {bad}"));
            assert!(c.is_err(), "{bad}");
        }
        // Herdado do mouse, mas limitado à faixa do controle.
        let c = Config::from_toml_str("[input]\nlong_press_ms = 120").expect("válido");
        assert_eq!(c.pad_long_press_ms(), 150);
        let c = Config::from_toml_str("[input]\nlong_press_ms = 1500").expect("válido");
        assert_eq!(c.pad_long_press_ms(), 1500);
        // Sem o campo, nada é gravado de volta.
        let text = toml::to_string(&GamepadConfig::default()).expect("serializa");
        assert!(!text.contains("long_press_ms"), "{text}");
    }

    #[test]
    fn gamepad_switcher_defaults_to_none_and_refuses_reserved_buttons() {
        let c = Config::from_toml_str("").expect("vazio é válido");
        assert_eq!(c.gamepad.switcher, None);
        // O Guide (0x13c = 316) é permitido.
        let c = Config::from_toml_str("[gamepad]\nswitcher = 316").expect("válido");
        assert_eq!(c.gamepad.switcher, Some(316));
        let back = Config::from_toml_str(&toml::to_string(&c).expect("serializa")).expect("lê");
        assert_eq!(back.gamepad.switcher, Some(316));
        for bad in [
            "[gamepad]\nswitcher = 314",                                // gatilho
            "[gamepad]\nswitcher = 304",                                // A
            "[gamepad]\nswitcher = 305",                                // B
            "[gamepad]\nswitcher = 544",                                // D-pad (BTN_DPAD_UP)
            "[gamepad.mouse]\ntoggle = 315\n[gamepad]\nswitcher = 315", // liga/desliga
            "[gamepad]\nswitcher = 307\n[gamepad.mouse.buttons]\n307 = { type = 'nothing' }",
        ] {
            assert!(Config::from_toml_str(bad).is_err(), "{bad}");
        }
        let item = "label = \"x\"\npad_button = 307\naction = { type = \"keys\", combo = \"a\" }";
        let input = format!("[gamepad]\nswitcher = 307\n[[menu.items]]\n{item}");
        let error = Config::from_toml_str(&input).unwrap_err().to_string();
        assert!(error.contains("gamepad.switcher"), "{error}");
    }

    #[test]
    fn empty_file_gives_defaults() {
        let c = Config::from_toml_str("").expect("vazio é válido");
        assert_eq!(c, Config::default());
    }

    #[test]
    fn parses_full_example() {
        let src = r#"
            [input]
            long_press_ms = 300
            excluded_apps = ["steam_app_570"]

            [buttons]
            back = { type = "radial_menu" }
            forward = { type = "dictation", mode = "post_process" }

            [[menu.items]]
            label = "Site"
            action = { type = "open_url", url = "https://kando.menu" }

            [[menu.items]]
            label = "Mais"
            [[menu.items.items]]
            label = "Terminal"
            action = { type = "launch", command = ["konsole"] }
        "#;
        let c = Config::from_toml_str(src).expect("exemplo válido");
        assert_eq!(c.input.long_press_ms, 300);
        assert_eq!(
            c.buttons.forward,
            ButtonRole::dictation(DictationMode::PostProcess)
        );
        assert!(c.menu.item_at(&[1, 0]).is_some());
    }

    #[test]
    fn dictation_modes_must_exist_everywhere() {
        let ok = r#"
            [buttons]
            forward = { type = "dictation", mode = "topicos" }
            [[menu.items]]
            label = "Ditado"
            action = { type = "dictation", mode = "corrigido" }
            [[dictation.modes]]
            id = "ingles"
            instruction = "Traduza para inglês."
            [[profiles]]
            apps = ["org.kde.konsole"]
            buttons = { forward = { type = "dictation", mode = "ingles" } }
        "#;
        let c = Config::from_toml_str(ok).expect("modos existentes");
        assert_eq!(c.dictation.modes.len(), 1);
        let bad = r#"
            [buttons]
            forward = { type = "dictation", mode = "fantasma" }
            [[menu.items]]
            label = "Mais"
            [[menu.items.items]]
            label = "Ditado"
            action = { type = "dictation", mode = "sumiu" }
            [[profiles]]
            apps = ["kitty"]
            buttons = { back = { type = "dictation", mode = "outro" } }
        "#;
        let Err(ConfigError::Invalid(errors)) = Config::from_toml_str(bad) else {
            panic!("modos inexistentes devem falhar");
        };
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("profiles[0].buttons.back"))
        );
    }

    #[test]
    fn studio_action_validates_tool_id() {
        let src = |tool: &str| {
            format!(
                r#"
            [[menu.items]]
            label = "Mais"
            [[menu.items.items]]
            label = "Estúdio"
            action = {{ type = "studio", open = {{ kind = "category", category = "text" }}, tool = "{tool}" }}
        "#
            )
        };
        assert!(Config::from_toml_str(&src("test.upper")).is_ok());
        let Err(ConfigError::Invalid(errors)) = Config::from_toml_str(&src("x.y")) else {
            panic!("ferramenta inexistente deve falhar");
        };
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("menu[0] `Mais`[0] `Estúdio`"),
            "{errors:?}"
        );
        assert!(errors[0].contains("x.y"), "{errors:?}");
    }

    #[test]
    fn button_without_mode_follows_default_mode() {
        let src = r#"
            [buttons]
            forward = { type = "dictation" }
            back = { type = "dictation", mode = "plain" }
            [dictation]
            default_mode = "corrigido"
        "#;
        let c = Config::from_toml_str(src).expect("válido");
        let default = c.dictation.default_mode;
        assert_eq!(c.buttons.forward, ButtonRole::Dictation { mode: None });
        assert_eq!(
            c.buttons.forward.dictation_mode(default),
            Some(DictationMode::parse("corrigido").expect("id válido"))
        );
        // `plain` explícito continua `Plain`, mesmo com outro padrão.
        assert_eq!(
            c.buttons.back.dictation_mode(default),
            Some(DictationMode::Plain)
        );
        assert_eq!(
            ButtonRole::RadialMenu { menu: None }.dictation_mode(default),
            None
        );
        // O papel padrão (sem `[buttons]`) também segue o padrão.
        let c = Config::from_toml_str("[dictation]\ndefault_mode = \"topicos\"\n").expect("válido");
        assert_eq!(
            c.buttons.forward.dictation_mode(c.dictation.default_mode),
            Some(DictationMode::parse("topicos").expect("id válido"))
        );
    }

    #[test]
    fn explicit_unknown_mode_still_rejected_and_missing_mode_is_not_checked() {
        let bad = "[buttons]\nforward = { type = \"dictation\", mode = \"fantasma\" }\n";
        assert!(matches!(
            Config::from_toml_str(bad),
            Err(ConfigError::Invalid(_))
        ));
        let ok = "[buttons]\nback = { type = \"dictation\" }\n";
        assert!(Config::from_toml_str(ok).is_ok());
    }

    #[test]
    fn default_menu_dictation_offers_with_and_without_ai() {
        let c = Config::default();
        let ditado = c.menu.item_at(&[0]).expect("Ditado é o primeiro item");
        assert_eq!(ditado.label, "Ditado");
        let leaves: Vec<_> = ditado
            .items
            .iter()
            .map(|i| (i.label.as_str(), i.action.clone()))
            .collect();
        assert_eq!(
            leaves,
            vec![
                (
                    "Com IA",
                    Some(Action::Dictation {
                        mode: c.dictation.default_mode
                    })
                ),
                (
                    "Sem IA",
                    Some(Action::Dictation {
                        mode: DictationMode::Plain
                    })
                ),
            ]
        );
        let com_ia = c.dictation.mode(c.dictation.default_mode).expect("existe");
        assert!(com_ia.provider.is_some(), "Com IA passa pela IA");
        let sem_ia = c.dictation.mode(DictationMode::Plain).expect("existe");
        assert!(sem_ia.provider.is_none(), "Sem IA não reescreve");
    }

    #[test]
    fn default_dictation_is_ai() {
        let c = Config::default();
        let default = c.dictation.default_mode;
        assert_eq!(default.id(), "natural");
        let spec = c.dictation.mode(default).expect("modo padrão existe");
        assert!(spec.provider.is_some(), "o modo padrão passa pela IA");
        assert_eq!(c.buttons.forward.dictation_mode(default), Some(default));
    }

    #[test]
    fn old_config_with_plain_and_post_process_still_loads() {
        let old = r#"
            [buttons]
            forward = { type = "dictation", mode = "plain" }
            back = { type = "dictation", mode = "post_process" }
            [dictation]
            default_mode = "plain"
            [[menu.items]]
            label = "Ditado"
            action = { type = "dictation", mode = "plain" }
            [[menu.items]]
            label = "Ditado corrigido"
            action = { type = "dictation", mode = "post_process" }
        "#;
        let c = Config::from_toml_str(old).expect("config antiga continua válida");
        assert_eq!(c.dictation.default_mode, DictationMode::Plain);
        assert_eq!(
            c.buttons.forward,
            ButtonRole::dictation(DictationMode::Plain)
        );
        assert_eq!(
            c.buttons.back,
            ButtonRole::dictation(DictationMode::PostProcess)
        );
    }

    #[test]
    fn old_config_with_builtin_local_provider_still_loads() {
        // Antes do lote F3 o `local` (Ollama) era embutido: a config não tinha o bloco.
        let old = r#"
            [dictation]
            default_provider = "local"
            default_mode = "topicos"
            [[dictation.modes]]
            id = "profissional"
            provider = "local"
        "#;
        let c = Config::from_toml_str(old).expect("config antiga com `local` continua válida");
        assert_eq!(c.dictation.default_provider, "local");
        let p = c.dictation.provider("local").expect("legado");
        assert!(p.is_local());
    }

    #[test]
    fn theme_defaults_to_toolbox_and_accepts_a_name() {
        assert_eq!(Config::default().theme, "toolbox");
        let c = Config::from_toml_str("theme = \"jellykit\"\n").expect("válido");
        assert_eq!(c.theme, "jellykit");
        let Err(ConfigError::Invalid(errors)) = Config::from_toml_str("theme = \"../Meu Tema\"\n")
        else {
            panic!("nome inválido deve falhar");
        };
        assert!(
            errors[0].starts_with("theme = \"../Meu Tema\" inválido"),
            "{errors:?}"
        );
    }

    #[test]
    fn show_descriptions_is_on_by_default_and_can_be_turned_off() {
        assert!(Config::default().show_descriptions);
        assert!(Config::from_toml_str("").expect("válido").show_descriptions);
        let c = Config::from_toml_str("show_descriptions = false\n").expect("válido");
        assert!(!c.show_descriptions);
    }

    #[test]
    fn default_menu_has_an_edit_drawer_with_delete() {
        let c = Config::default();
        let labels: Vec<&str> = c.menu.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["Ditado", "Editar", "Apps"]);
        let edit = &c.menu.items[1];
        let excluir = edit.items.last().expect("Excluir");
        assert_eq!(excluir.label, "Excluir");
        assert_eq!(excluir.icon.as_deref(), Some("edit-delete"));
        assert_eq!(
            excluir.action,
            Some(Action::Keys {
                combo: "delete".into()
            })
        );
        assert_eq!(edit.description(), "Abre: Copiar, Colar, Excluir");
    }

    #[test]
    fn button_theme_wins_over_general_and_drawer_wins_over_button() {
        let src = r#"
            theme = "toolbox"
            [buttons.back]
            type = "radial_menu"
            theme = "memphis"
            [[menu.items]]
            label = "Neon"
            theme = "cyberpunk"
            [[menu.items.items]]
            label = "Copiar"
            action = { type = "keys", combo = "ctrl+c" }
            [[menu.items]]
            label = "Colar"
            action = { type = "keys", combo = "ctrl+v" }
        "#;
        let c = Config::from_toml_str(src).expect("válido");
        assert_eq!(c.buttons.theme_for(SideButton::Back), Some("memphis"));
        assert_eq!(c.buttons.theme_for(SideButton::Forward), None);
        assert_eq!(c.effective_theme(&c.menu, &[], SideButton::Back), "memphis");
        assert_eq!(
            c.effective_theme(&c.menu, &[], SideButton::Forward),
            "toolbox"
        );
        assert_eq!(
            c.effective_theme(&c.menu, &[0], SideButton::Back),
            "cyberpunk"
        );
    }

    #[test]
    fn button_theme_lives_in_the_button_table_and_round_trips() {
        // Formato do plano: o tema na tabela do botão, junto do papel.
        let src = r#"
            [buttons.back]
            type = "radial_menu"
            theme = "cyberpunk"
            [buttons.forward]
            type = "dictation"
            mode = "post_process"
            theme = "arcade"
        "#;
        let c = Config::from_toml_str(src).expect("válido");
        assert_eq!(c.buttons.back, ButtonRole::RadialMenu { menu: None });
        assert_eq!(
            c.buttons.forward,
            ButtonRole::dictation(DictationMode::PostProcess)
        );
        assert_eq!(c.buttons.theme_for(SideButton::Back), Some("cyberpunk"));
        assert_eq!(c.buttons.theme_for(SideButton::Forward), Some("arcade"));
        assert_eq!(
            c.effective_theme(&c.menu, &[], SideButton::Back),
            "cyberpunk"
        );

        // Ida e volta: o tema volta para a tabela do botão.
        let text = toml::to_string(&c).expect("serializa");
        assert!(text.contains("theme = \"cyberpunk\""), "{text}");
        assert!(!text.contains("[buttons.theme]"), "{text}");
        assert_eq!(Config::from_toml_str(&text).expect("relê"), c);

        // Sem tema, nada de `theme` a mais nos botões.
        let text = toml::to_string(&Config::default()).expect("serializa");
        let parsed: toml::Value = toml::from_str(&text).expect("TOML");
        for button in ["back", "forward"] {
            assert!(parsed["buttons"][button].get("theme").is_none(), "{text}");
        }
    }

    #[test]
    fn button_tables_without_theme_keep_loading() {
        let old = r#"
            [buttons]
            back = { type = "dictation", mode = "post_process" }
            forward = { type = "disabled" }
        "#;
        let c = Config::from_toml_str(old).expect("TOML antigo continua válido");
        assert_eq!(
            c.buttons.back,
            ButtonRole::dictation(DictationMode::PostProcess)
        );
        assert_eq!(c.buttons.forward, ButtonRole::Disabled);
        assert_eq!(c.buttons.theme, ButtonThemes::default());
        // Botão ausente fica com o padrão.
        let c = Config::from_toml_str("[buttons]\nforward = { type = \"disabled\" }\n")
            .expect("válido");
        assert_eq!(c.buttons.back, ButtonRole::RadialMenu { menu: None });
        // Um jeito só: a tabela `[buttons.theme]` não existe.
        assert!(Config::from_toml_str("[buttons.theme]\nback = \"cyberpunk\"\n").is_err());
    }

    #[test]
    fn legacy_window_theme_is_never_checked_nor_referenced() {
        // A janela tem visual fixo: `window_theme` é legado, lido e ignorado. Qualquer valor
        // abre, e nenhum entra nas referências (o daemon não avisa, o Backup não exige).
        for value in [
            "anotado",
            "seguir",
            "tema-que-sumiu",
            "",
            "Meu Tema!",
            "../x",
        ] {
            let source = format!("[settings]\nwindow_theme = {value:?}\n");
            let config = Config::from_toml_str(&source).unwrap_or_else(|e| panic!("{value}: {e}"));
            assert_eq!(config.settings.window_theme, value);
            assert!(
                config
                    .referenced_themes()
                    .iter()
                    .all(|(field, _)| field != "settings.window_theme"),
                "{value}"
            );
        }
    }

    #[test]
    fn window_themes_have_defaults_and_accept_names() {
        let c = Config::default();
        assert_eq!(c.settings.window_theme, "anotado");
        assert_eq!(c.clipboard.theme, "");
        assert_eq!(c.clipboard_theme(), "toolbox");
        let c = Config::from_toml_str(
            "theme = \"jellykit\"\n[clipboard]\ntheme = \"bege\"\n[settings]\nwindow_theme = \"minimal\"\n",
        )
        .expect("válido");
        assert_eq!(c.clipboard_theme(), "bege");
        assert_eq!(c.settings.window_theme, "minimal");
        // Histórico sem tema segue o geral.
        let c = Config::from_toml_str("theme = \"jellykit\"\n").expect("válido");
        assert_eq!(c.clipboard_theme(), "jellykit");
    }

    #[test]
    fn theme_names_are_checked_for_format_everywhere() {
        let bad = r#"
            [buttons]
            forward = { type = "dictation", theme = "Meu Tema" }
            [clipboard]
            theme = "../x"
            [[menu.items]]
            label = "Neon"
            theme = "Neon!"
            [[menu.items.items]]
            label = "Copiar"
            action = { type = "keys", combo = "ctrl+c" }
        "#;
        let Err(ConfigError::Invalid(errors)) = Config::from_toml_str(bad) else {
            panic!("nomes inválidos devem falhar");
        };
        assert_eq!(errors.len(), 3, "{errors:?}");
        for field in ["buttons.forward.theme", "clipboard.theme", "`Neon!`"] {
            assert!(
                errors.iter().any(|e| e.contains(field)),
                "{field}: {errors:?}"
            );
        }
    }

    #[test]
    fn referenced_themes_lists_every_place_with_a_name() {
        let src = r#"
            theme = "jellykit"
            [buttons]
            back = { type = "radial_menu", theme = "memphis" }
            [clipboard]
            theme = "bege"
            [settings]
            window_theme = "comando"
            [[menu.items]]
            label = "Neon"
            theme = "cyberpunk"
            [[menu.items.items]]
            label = "Mais"
            theme = "bauhaus"
            [[menu.items.items.items]]
            label = "Copiar"
            action = { type = "keys", combo = "ctrl+c" }
            [[profiles]]
            apps = ["kitty"]
            [[profiles.menu.items]]
            label = "Arcade"
            theme = "arcade"
            [[profiles.menu.items.items]]
            label = "Colar"
            action = { type = "keys", combo = "ctrl+v" }
        "#;
        let c = Config::from_toml_str(src).expect("válido");
        let names: Vec<&str> = c.referenced_themes().into_iter().map(|(_, n)| n).collect();
        assert_eq!(
            names,
            [
                "jellykit",
                "memphis",
                "bege",
                "cyberpunk",
                "bauhaus",
                "arcade"
            ]
        );
    }

    #[test]
    fn old_toml_without_new_theme_fields_still_loads() {
        let old = r#"
            theme = "jellykit"
            show_descriptions = false
            [buttons]
            back = { type = "radial_menu" }
            forward = { type = "dictation" }
            [clipboard]
            max_entries = 100
            [[menu.items]]
            label = "Mais"
            icon = "folder"
            [[menu.items.items]]
            label = "Terminal"
            action = { type = "launch", command = ["konsole"] }
        "#;
        let c = Config::from_toml_str(old).expect("TOML antigo continua válido");
        assert_eq!(c.buttons.theme, ButtonThemes::default());
        assert_eq!(c.settings, SettingsConfig::default());
        assert_eq!(c.menu.items[0].theme, None);
        assert_eq!(c.menu.items[0].items[0].highlight, None);
        assert_eq!(
            c.effective_theme(&c.menu, &[0], SideButton::Back),
            "jellykit"
        );
    }

    #[test]
    fn window_to_mouse_monitor_is_off_by_default_and_parses() {
        assert!(!Config::default().input.window_to_mouse_monitor);
        let c = Config::from_toml_str("[input]\nwindow_to_mouse_monitor = true\n").expect("config");
        assert!(c.input.window_to_mouse_monitor);
    }

    #[test]
    fn rejects_out_of_range_threshold_and_unknown_keys() {
        let err = Config::from_toml_str("[input]\nlong_press_ms = 10\n").unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)));
        let err = Config::from_toml_str("[input]\nlong_pres_ms = 300\n").unwrap_err();
        assert!(matches!(err, ConfigError::Parse(_)));
    }

    #[test]
    fn reduced_motion_defaults_to_true_and_can_be_disabled() {
        assert!(
            Config::from_toml_str("")
                .expect("padrão")
                .respect_reduced_motion
        );
        assert!(
            !Config::from_toml_str("respect_reduced_motion = false")
                .expect("válido")
                .respect_reduced_motion
        );
    }

    #[test]
    fn motion_intensity_defaults_to_medio_and_theme_can_override() {
        let c = Config::default();
        assert_eq!(c.motion_intensity, MotionIntensity::Medio);
        assert!(c.motion_loop);
        let c = Config::from_toml_str("motion_intensity = \"exagerado\"\nmotion_loop = false\n")
            .expect("válido");
        assert_eq!(c.motion_intensity, MotionIntensity::Exagerado);
        assert!(!c.motion_loop);
        let padrao = Theme::toolbox();
        assert_eq!(
            c.motion_amplitude(&padrao),
            1.45,
            "sem sobrescrita, vale a global"
        );
        assert_eq!(c.time_scale(&padrao), 1.0, "a intensidade não muda o tempo");
        let mut calmo = Theme::toolbox();
        calmo.motion.intensity = Some(MotionIntensity::Sem);
        assert_eq!(c.motion_amplitude(&calmo), 0.0, "a do tema vence a global");
        assert_eq!(c.time_scale(&calmo), 0.0, "sem animação, sem tempo");
        let acento = Config::from_toml_str("motion_intensity = \"médio\"\n").expect("com acento");
        assert_eq!(acento.motion_intensity, MotionIntensity::Medio);
        assert!(matches!(
            Config::from_toml_str("motion_intensity = \"forte\"\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn fator_de_animacao_do_kde_so_pela_chave_do_grupo_kde() {
        let exemplo = "[General]\nAnimationDurationFactor=9\n[KDE]\nLookAndFeelPackage=x\nAnimationDurationFactor=0\n";
        assert_eq!(kde_animation_factor(exemplo.lines()), Some(0.0));
        let metade = "[KDE][$i]\nAnimationDurationFactor[$i]=0.5\n";
        assert_eq!(kde_animation_factor(metade.lines()), Some(0.5));
        assert_eq!(
            kde_animation_factor("[KDE]\nAnimationDurationFactor=20".lines()),
            Some(4.0)
        );
        // Fora do grupo, sem a chave ou com valor inválido: vale o padrão (1).
        assert_eq!(
            kde_animation_factor("[General]\nAnimationDurationFactor=0".lines()),
            None
        );
        assert_eq!(
            kde_animation_factor("[KDE]\nAnimationDurationFactor=-1".lines()),
            None
        );
        assert_eq!(
            kde_animation_factor("[KDE]\nAnimationDurationFactor=abc".lines()),
            None
        );
        assert_eq!(kde_animation_factor(std::iter::empty::<&str>()), None);
        // Dois grupos `[KDE]`: vale a última ocorrência, como no KConfig.
        assert_eq!(
            kde_animation_factor(
                "[KDE]\nAnimationDurationFactor=0\n[General]\nX=1\n[KDE]\nAnimationDurationFactor=0.5"
                    .lines()
            ),
            Some(0.5)
        );
    }

    #[test]
    fn backdrop_defaults_keep_todays_look() {
        let c = Config::from_toml_str("").expect("config vazio é válido");
        let toolbox = Theme::toolbox();
        assert_eq!(c.backdrop_mode(&toolbox), BackdropMode::Disco);
        assert_eq!(
            toolbox.backdrop.letter(BackdropMode::Disco),
            VariantLetter::A
        );
        assert_eq!(c.time_scale(&toolbox), 1.0);
        assert_eq!(
            c.motion_amplitude(&toolbox),
            1.0,
            "Médio = o movimento de hoje"
        );
        assert!(c.motion_loop_for(&toolbox));
        assert_eq!(c.motion_speed_for(&toolbox), 1.0);
    }

    #[test]
    fn theme_overrides_win_over_global() {
        let c = Config::from_toml_str("menu_backdrop = \"pilulas\"\nmotion_speed = 1.2\n")
            .expect("válido");
        let mut catalog = crate::theme::ThemeCatalog::new();
        catalog
            .add_user(
                "meu",
                "[backdrop]\nmode = \"anel\"\nanel = \"C\"\n[motion]\nspeed = 0.5\nloop_on = false\n",
            )
            .expect("TOML legível");
        let meu = catalog.resolve("meu").expect("válido");
        assert_eq!(c.backdrop_mode(&meu), BackdropMode::Anel);
        assert_eq!(meu.backdrop.letter(BackdropMode::Anel), VariantLetter::C);
        assert_eq!(meu.backdrop.letter(BackdropMode::Disco), VariantLetter::A);
        assert_eq!(c.time_scale(&meu), 2.0);
        assert!(!c.motion_loop_for(&meu));
        // Sem sobrescrita no tema, valem as globais.
        let toolbox = Theme::toolbox();
        assert_eq!(c.backdrop_mode(&toolbox), BackdropMode::Pilulas);
        assert_eq!(c.motion_speed_for(&toolbox), 1.2);
        let acento = Config::from_toml_str("menu_backdrop = \"pílulas\"\n").expect("com acento");
        assert_eq!(acento.menu_backdrop, BackdropMode::Pilulas);
    }

    #[test]
    fn speed_out_of_range_is_rejected() {
        for bad in [
            "motion_speed = 0.1\n",
            "motion_speed = 1.6\n",
            "motion_speed = nan\n",
            "motion_speed = inf\n",
            "motion_speed = -inf\n",
        ] {
            assert!(
                matches!(Config::from_toml_str(bad), Err(ConfigError::Invalid(_))),
                "{bad}"
            );
        }
        for good in ["motion_speed = 0.25\n", "motion_speed = 1.5\n"] {
            assert!(Config::from_toml_str(good).is_ok(), "{good}");
        }
        // No tema, velocidade fora da faixa invalida o tema (que cai no padrão, com aviso).
        let mut catalog = crate::theme::ThemeCatalog::new();
        for (name, speed) in [("rapido", "3.0"), ("nulo", "nan"), ("infinito", "inf")] {
            catalog
                .add_user(name, &format!("[motion]\nspeed = {speed}\n"))
                .expect("TOML legível");
            assert!(catalog.resolve(name).is_err(), "{speed}");
        }
    }

    #[test]
    fn invalid_theme_speed_falls_back_to_global() {
        let c = Config::from_toml_str("motion_speed = 0.5\n").expect("válido");
        let mut toolbox = Theme::toolbox();
        // Tema montado em código, sem passar pela validação: vale a global válida.
        for bad in [f32::NAN, f32::INFINITY, 0.1, 3.0] {
            toolbox.motion.speed = Some(bad);
            assert_eq!(c.motion_speed_for(&toolbox), 0.5, "{bad}");
        }
        // As duas inválidas: 1,0.
        let mut c = c;
        c.motion_speed = f32::NAN;
        assert_eq!(c.motion_speed_for(&toolbox), 1.0);
        toolbox.motion.speed = Some(0.8);
        assert_eq!(c.motion_speed_for(&toolbox), 0.8);
    }

    #[test]
    fn motion_settings_join_time_amplitude_and_loop() {
        let c = Config::from_toml_str(
            "motion_speed = 0.5\nmotion_intensity = \"sutil\"\nmotion_loop = false\n",
        )
        .expect("válido");
        let toolbox = Theme::toolbox();
        assert_eq!(
            c.motion_settings(&toolbox),
            MotionSettings {
                time_scale: 2.0,
                amplitude: MotionIntensity::Sutil.amplitude(),
                loop_on: false,
            }
        );
        assert_eq!(
            Config::default().motion_settings(&toolbox),
            MotionSettings::default()
        );
    }

    #[test]
    fn sem_intensity_stops_time() {
        for speed in ["0.25", "1.0", "1.5"] {
            let c = Config::from_toml_str(&format!(
                "motion_intensity = \"sem\"\nmotion_speed = {speed}\n"
            ))
            .expect("válido");
            let toolbox = Theme::toolbox();
            assert_eq!(c.time_scale(&toolbox), 0.0, "{speed}");
            assert_eq!(c.motion_amplitude(&toolbox), 0.0, "{speed}");
        }
    }
}

#[cfg(test)]
mod button_role_tests {
    use super::*;

    const FRONT_MENU: &str = r#"
[buttons.forward]
type = "radial_menu"
menu = "frente"
theme = "pixel"

[[menus.frente.items]]
label = "Copiar"
theme = "noturno"
action = { type = "keys", combo = "ctrl+c" }
"#;

    fn errors(source: &str) -> Vec<String> {
        match Config::from_toml_str(source) {
            Err(ConfigError::Invalid(errors)) => errors,
            other => panic!("esperava config inválida: {other:?}"),
        }
    }

    #[test]
    fn old_buttons_config_still_parses_and_round_trips() {
        let c = Config::from_toml_str(
            "[buttons.back]\ntype = \"radial_menu\"\n[buttons.forward]\ntype = \"dictation\"\n",
        )
        .unwrap();
        assert_eq!(c.buttons.back, ButtonRole::RadialMenu { menu: None });
        assert!(c.menus.is_empty());
        let written = toml::to_string(&c).unwrap();
        assert!(!written.contains("menus"), "{written}");
        assert!(!written.contains("menu = "), "{written}");
        assert_eq!(Config::from_toml_str(&written).unwrap(), c);
    }

    #[test]
    fn forward_radial_menu_uses_named_menu() {
        let c = Config::from_toml_str(FRONT_MENU).unwrap();
        let name = Some("frente".to_owned());
        assert_eq!(c.buttons.forward, ButtonRole::RadialMenu { menu: name });
        assert_eq!(c.menus["frente"].items[0].label, "Copiar");
        assert_eq!(c.menu, default_menu());
        let written = toml::to_string(&c).unwrap();
        assert_eq!(Config::from_toml_str(&written).unwrap(), c);
    }

    #[test]
    fn missing_named_menu_is_a_config_error_with_field() {
        let e = errors("[buttons.forward]\ntype = \"radial_menu\"\nmenu = \"frente\"\n");
        assert!(
            e.iter().any(|e| e.contains("buttons.forward.menu")),
            "{e:?}"
        );
        let e = errors(
            "[[profiles]]\napps = [\"a\"]\n[profiles.buttons.back]\ntype = \"radial_menu\"\nmenu = \"x\"\n",
        );
        assert!(
            e.iter()
                .any(|e| e.contains("profiles[0].buttons.back.menu")),
            "{e:?}"
        );
    }

    #[test]
    fn named_menu_may_be_empty_but_its_items_are_checked() {
        Config::from_toml_str("[menus.frente]\nitems = []\n").unwrap();
        let e = errors("[[menus.frente.items]]\nlabel = \"X\"\n");
        assert!(e.iter().any(|e| e.starts_with("menus.frente")), "{e:?}");
        let e = errors(
            "[[menus.frente.items]]\nlabel = \"X\"\naction = { type = \"dictation\", mode = \"nada\" }\n",
        );
        assert!(e.iter().any(|e| e.contains("menus.frente")), "{e:?}");
    }

    #[test]
    fn action_role_parses_keys_combo() {
        let c = Config::from_toml_str(
            "[buttons.forward]\ntype = \"action\"\naction = { type = \"keys\", combo = \"Alt+Tab\" }\ntheme = \"pixel\"\n",
        )
        .unwrap();
        let action = Action::Keys {
            combo: "Alt+Tab".into(),
        };
        assert_eq!(c.buttons.forward, ButtonRole::Action { action });
        assert_eq!(c.buttons.theme.forward.as_deref(), Some("pixel"));
        let written = toml::to_string(&c).unwrap();
        assert_eq!(Config::from_toml_str(&written).unwrap(), c);
    }

    #[test]
    fn action_role_is_validated_with_field() {
        let e = errors(
            "[buttons.forward]\ntype = \"action\"\naction = { type = \"keys\", combo = \"\" }\n",
        );
        assert!(
            e.iter().any(|e| e.starts_with("buttons.forward.action")),
            "{e:?}"
        );
        let e = errors(
            "[buttons.back]\ntype = \"action\"\naction = { type = \"dictation\", mode = \"nada\" }\n",
        );
        assert!(e.iter().any(|e| e.contains("buttons.back")), "{e:?}");
    }

    #[test]
    fn named_menu_themes_are_listed_and_forgotten() {
        let mut c = Config::from_toml_str(FRONT_MENU).unwrap();
        assert!(
            c.referenced_themes()
                .iter()
                .any(|(f, t)| f == "menus.frente `Copiar`" && *t == "noturno")
        );
        c.forget_theme("noturno");
        assert_eq!(c.menus["frente"].items[0].theme, None);
    }

    #[test]
    fn thumbnails_roundtrip_only_on_a_window_switch_shortcut() {
        let src = r#"
            [buttons.forward]
            type = "action"
            action = { type = "keys", combo = "Alt+Tab" }
            window_switcher = "radial_thumbnails"
        "#;
        let cfg = Config::from_toml_str(src).expect("Miniaturas com Alt+Tab");
        assert_eq!(
            cfg.buttons.window_switcher_for(SideButton::Forward).id(),
            "radial_thumbnails"
        );
        assert_eq!(
            Config::from_toml_str(&toml::to_string(&cfg).unwrap()).unwrap(),
            cfg
        );
        assert!(Config::from_toml_str(&src.replace("Alt+Tab", "Ctrl+Tab")).is_err());
    }

    // Leva 3b, Task 12.
    #[test]
    fn window_switcher_choice_defaults_roundtrips_and_validates() {
        use crate::action::WindowSwitcher;

        let default = Config::default();
        assert_eq!(
            default.buttons.window_switcher_for(SideButton::Back),
            WindowSwitcher::Kde
        );
        assert_eq!(
            default.buttons.window_switcher_for(SideButton::Forward),
            WindowSwitcher::Kde
        );
        let serialized_default = toml::to_string(&default).unwrap();
        assert!(
            !serialized_default.contains("window_switcher"),
            "{serialized_default}"
        );

        let src = r#"
            [buttons.forward]
            type = "action"
            action = { type = "keys", combo = "Alt+Tab" }
            window_switcher = "radial"
        "#;
        let c = Config::from_toml_str(src).expect("Alt+Tab com seletor radial é válido");
        assert_eq!(
            c.buttons.window_switcher_for(SideButton::Forward),
            WindowSwitcher::Radial
        );
        assert_eq!(
            c.buttons.window_switcher_for(SideButton::Back),
            WindowSwitcher::Kde
        );
        let written = toml::to_string(&c).unwrap();
        assert!(
            written.contains("window_switcher = \"radial\""),
            "{written}"
        );
        assert_eq!(Config::from_toml_str(&written).unwrap(), c);

        // Meta+Tab também aceita o seletor radial.
        let meta = r#"
            [buttons.back]
            type = "action"
            action = { type = "keys", combo = "Meta+Tab" }
            window_switcher = "radial"
        "#;
        assert!(Config::from_toml_str(meta).is_ok());

        // Fora de um combo de trocar janela (inclusive troca de aba como Ctrl+Tab e Ctrl+grave),
        // `window_switcher = "radial"` é rejeitado.
        for bad in [
            "[buttons.forward]\ntype = \"action\"\naction = { type = \"keys\", combo = \"Ctrl+Tab\" }\nwindow_switcher = \"radial\"\n",
            "[buttons.forward]\ntype = \"action\"\naction = { type = \"keys\", combo = \"Ctrl+grave\" }\nwindow_switcher = \"radial\"\n",
            "[buttons.forward]\ntype = \"action\"\naction = { type = \"keys\", combo = \"Ctrl+V\" }\nwindow_switcher = \"radial\"\n",
            "[buttons.forward]\ntype = \"dictation\"\nwindow_switcher = \"radial\"\n",
            "[buttons.back]\ntype = \"radial_menu\"\nwindow_switcher = \"radial\"\n",
        ] {
            let errs = errors(bad);
            assert!(
                errs.iter().any(|e| e.contains("window_switcher")),
                "{bad}: {errs:?}"
            );
        }
        assert!(
            Config::from_toml_str(
                "[buttons.forward]\ntype = \"action\"\naction = { type = \"keys\", combo = \"Alt+Tab\" }\nwindow_switcher = \"invalido\"\n"
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod forget_tests {
    use super::*;
    #[test]
    fn forget_theme_resets_every_reference() {
        let mut config = Config {
            theme: "meu".into(),
            ..Config::default()
        };
        config.buttons.theme.back = Some("meu".into());
        config.buttons.theme.forward = Some("outro".into());
        config.clipboard.theme = "meu".into();
        // O legado não é uma referência: fica como está.
        config.settings.window_theme = "meu".into();
        config.menu.items[0].theme = Some("meu".into());
        config.menu.items[0].items = vec![config.menu.items[1].clone()];
        config.menu.items[0].items[0].theme = Some("meu".into());
        config.profiles.push(Profile {
            name: None,
            apps: vec!["teste".into()],
            disabled: false,
            menu: Some(config.menu.clone()),
            buttons: None,
        });
        config.forget_theme("meu");
        assert_eq!(config.theme, "toolbox");
        assert_eq!(config.buttons.theme.back, None);
        assert_eq!(config.buttons.theme.forward.as_deref(), Some("outro"));
        assert!(config.clipboard.theme.is_empty());
        assert_eq!(config.settings.window_theme, "meu");
        assert!(
            config
                .referenced_themes()
                .iter()
                .all(|(_, name)| *name != "meu")
        );
    }

    #[test]
    fn snippets_default_to_examples_and_can_be_emptied() {
        assert_eq!(Config::from_toml_str("").unwrap().snippets.len(), 2);
        assert!(
            Config::from_toml_str("snippets = []")
                .unwrap()
                .snippets
                .is_empty()
        );
        let one = "[[snippets]]\nname = \"Oi\"\ntext = \"olá\"\n";
        assert_eq!(Config::from_toml_str(one).unwrap().snippets[0].name, "Oi");
        assert!(Config::from_toml_str(&one.repeat(2)).is_err());
    }
    #[test]
    fn text_ai_preview_is_off_by_default() {
        assert!(!Config::default().text_ai.preview);
        assert!(!Config::from_toml_str("").unwrap().text_ai.preview);
        let on = Config::from_toml_str("[text_ai]\npreview = true").unwrap();
        assert!(on.text_ai.preview);
    }
}
