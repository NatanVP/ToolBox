//! Integrações Linux do ToolBox (KDE Plasma 6 Wayland primeiro).
//!
//! Cada módulo tem um dono no plano `docs/superpowers/plans/2026-12-02-fase1-prova-de-conceito.md`
//! e expõe só a interface fixada lá.

// O overlay também é raiz de um exemplo; este nome resolve a mesma API nos dois alvos.
#[cfg(feature = "overlay-example")]
extern crate self as toolbox_linux;

pub mod actions;
// Ícone do aplicativo (o "Valete cursor"): nome no tema e PNGs embutidos como reserva.
pub mod app_icon;
// Botões, campos e cores das janelas do serviço.
mod clip_widgets;
pub mod clip_window;
pub mod clipboard;
pub mod handy;
pub mod handy_log;
// O `icons.rs` é carregado uma vez só: com a feature `overlay-example`, o `overlay.rs` (que
// também é a raiz do exemplo) o declara, e aqui ele só é reexportado.
#[cfg(not(feature = "overlay-example"))]
pub mod icons;
#[cfg(feature = "overlay-example")]
pub use overlay::icons;
// Leva 4, Task 8: controle (gamepad) abre e guia o menu radial.
pub mod gamepad;
pub mod input;
pub mod kde;
pub mod keyboard;
pub mod krunner;
pub mod kwin;
// Fase 3, Task 2: fuso local das transformações de data.
pub mod localtime;
pub mod media;
pub mod mic_level;
pub mod overlay;
mod pad_grab;
pub mod pad_mouse;
pub mod probe;
pub mod rewrite;
// Fase 3, Task 1: ler e substituir o texto selecionado.
pub mod selection;
pub mod signals;
// Os exemplos isolados usam as mesmas primitivas evdev/uinput do daemon.
#[doc(hidden)]
pub mod sys;
pub mod tray;
pub mod watch;

pub mod capture;
pub mod file_tools;
// Foco de teclado do menu radial, esperado antes de colar.
pub mod focus;
// Auxiliar isolado (systemd-run) comum a file_tools e capture.
pub mod isolated;
pub mod ocr;
// Leva 3, Task 3: recortes fixados como imagens flutuantes sempre por cima.
pub mod pin;
// Leva 4, Task 2: cartão "Perguntar sobre a tela".
pub mod screen_ask;
// Leva 3b, Task 12: metadados de .desktop sob demanda para o seletor de janelas radial.
pub mod desktop_apps;

/// Uid efetivo do processo, para conferir o dono de arquivos privados em `$XDG_RUNTIME_DIR`.
pub fn effective_uid() -> u32 {
    // SAFETY: geteuid não recebe ponteiros, não tem pré-condições e nunca falha.
    unsafe { libc::geteuid() }
}
