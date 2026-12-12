//! Núcleo portável do ToolBox.
//!
//! Nada aqui depende do sistema operacional: as integrações de plataforma
//! (`toolbox-linux`, futuramente Windows/macOS) produzem e consomem os tipos
//! deste crate. Decisões em `docs/research/00-decisoes.md`.

pub mod action;
pub mod clip_history;
pub mod config;
pub mod event;
pub mod gesture;
pub mod menu;
pub mod pad_mouse;
pub mod profile;
pub mod theme;

pub use action::{Action, DictationMode, MediaOp, PasteFormat, WindowSwitcher};
pub use config::{ButtonRole, ButtonWindowSwitchers, Config, ConfigError, GamepadConfig};
pub use event::{
    AimSource, CtlCommand, DaemonEvent, MenuOutcome, PadEvent, SideButton, WindowInfo,
};
pub use menu::{Menu, MenuItem};
pub use profile::{Block, ButtonsOverride, Effective, Profile, resolve};
pub use theme::{Rgba, Theme, ThemeCatalog, ThemeError};

pub mod dictation;
pub mod paste_as;
pub mod rewrite;
pub mod smart;
pub mod snippets;
pub mod studio;
pub mod transform;
pub mod window_switcher;
pub mod word_diff;

pub mod files;
