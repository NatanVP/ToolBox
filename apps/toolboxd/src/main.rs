//! Daemon do ToolBox.
//!
//! ```text
//! toolboxd              # roda o daemon (captura + IPC)
//! toolboxd ctl <cmd>    # cliente: pause | resume | toggle | menu | reload | quit
//!                       #   | dictate [modo] | dictate-stop | dictate-cancel | dictate-toggle
//!                       #   | repetir (refaz a última ação repetível)
//!                       #   | clip (abre a janela do histórico de clipboard)
//!                       #   | clip-clear (apaga o histórico de clipboard, memória e disco)
//!                       #   | estudio-aplicar <ferramenta> (roda no texto do clipboard)
//! toolboxd doctor [--json] # diagnóstico só de leitura (código != 0 se algo essencial falha);
//!                       #   sem `--json`, mede o serviço por 10 s (linha "desempenho")
//! toolboxd --no-devices # daemon sem mouse nem teclado virtual (teste de desempenho)
//! toolboxd init-config  # grava o config.toml comentado (sem sobrescrever)
//! toolboxd handy-hook install|uninstall|status   # hook de transcrição do Handy (opt-in)
//! toolboxd chatgpt login [--reset]|status|logout # Sign in with ChatGPT (provedor `chatgpt`)
//! toolboxd eval-dictation [opções] | --list-models # avaliador do ditado (corpus pt-BR)
//! toolboxd pin-check [png] # verificação visual de imagem fixada na tela (sem alterar config)
//! ```
//!
//! Chamado como `…/hooks/transcription` (link simbólico criado por `handy-hook install`), o
//! binário entra no modo hook do Handy (`hook`): stdin → daemon → stdout, sempre com saída 0.
//!
//! Logs em stderr, filtro por `RUST_LOG` (padrão `info`). Nunca registram teclas, clipboard,
//! títulos de janela nem texto ditado.
//!
//! Encerramento limpo com `toolboxd ctl quit`, SIGINT ou SIGTERM, nesta ordem e com prazo total
//! de [`SHUTDOWN_BUDGET`]: fecha o menu, cancela o ditado em andamento, solta o grab do mouse,
//! descarrega o script do KWin e apaga o socket.
//!
//! Threads: captura (`toolbox-linux::input`), overlay, KWin, bandeja, observador do
//! `config.toml`, IPC, sinais, a thread de trabalho (Handy e ações, que podem demorar segundos),
//! o socket do hook (uma thread por pedido), uma thread por reescrita de ditado (`dictation`) e
//! o histórico de clipboard (`clip_service`: monitor do compositor, histórico e gravação com
//! debounce) e, só depois da primeira abertura, a janela do histórico (`clip_ui`, conduzida pela
//! thread de trabalho). O laço principal só despacha.
//!
//! O `config.toml` é recarregado sozinho quando muda (inotify). Uma versão inválida é recusada:
//! a anterior continua valendo e a bandeja mostra o aviso até uma versão válida chegar.

mod activity;
mod chatgpt_cli;
mod clip_service;
mod clip_store;
mod clip_ui;
mod dictation;
mod doctor;
mod eval;
mod hook;
mod ipc;
mod krunner;
mod logic;
mod pad_mouse_hold;
mod perf;
mod session;
mod settings;
#[cfg(test)]
mod text_eval;
mod text_tools;
mod window_theme;
mod worker;

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use toolbox_core::{Action, DaemonEvent, WindowInfo, WindowSwitcher};
use toolbox_linux::focus::FocusGate;
use toolbox_linux::gamepad::{GamepadHandle, PadSettings};
use toolbox_linux::handy::Handy;
use toolbox_linux::input::InputHandle;
use toolbox_linux::keyboard::VirtualKeyboard;
use toolbox_linux::kwin::KwinHandle;
use toolbox_linux::overlay::{OpenMode, OverlayHandle};
use toolbox_linux::tray::{TrayHandle, TrayState};
use toolbox_linux::watch::ConfigWatcher;

use crate::clip_service::{ClipService, ClipTransient};
use crate::logic::{Effect, Indicator, State};
use crate::worker::{Job, Keys, NoKeyboard, Real, SharedKeys, Worker};

/// Prazo total do encerramento; o que não terminar a tempo é abandonado (o processo sai).
const SHUTDOWN_BUDGET: Duration = Duration::from_secs(6);

const USAGE: &str = "uso: toolboxd [init-config | doctor [--json] | ctl pause|resume|toggle|menu|reload|quit \
                     | ctl dictate [modo] | ctl dictate-stop|dictate-cancel|dictate-toggle \
                     | ctl clip|clip-clear|repetir \
                     | ctl estudio-aplicar <ferramenta> \
                     | handy-hook install|uninstall|status \
                     | chatgpt login [--reset]|status|logout \
                     | eval-dictation [--modes a,b] [--models x,y] [--repeat n] [--cases filtro] \
                     | eval-dictation --list-models \
                     | pin-check [png]]";

/// Manda ao overlay o tema geral e os temas dos botões e das gavetas, cada um com o seu
/// movimento ([`toolbox_core::Config::motion_settings`]: tempo, amplitude e loop, o do tema
/// vencendo o global). Só o tempo é multiplicado pelo "Reduzir movimento" do Plasma
/// (`AnimationDurationFactor` do `kdeglobals`, lido de novo a cada recarga; 0 desliga tudo).
/// Só o número vai para o log.
fn send_themes(
    overlay: &OverlayHandle,
    config: &toolbox_core::Config,
    theme: &toolbox_core::theme::Theme,
    others: &[toolbox_core::theme::Theme],
) {
    let kde = toolbox_linux::kde::animation_factor();
    tracing::debug!(kde_factor = ?kde, "fator de animação do KDE");
    overlay.set_themes(overlay_themes(config, theme, others, kde));
}

/// O geral (`theme`) e os outros temas como o overlay os recebe: cada um com o movimento em
/// vigor ([`effective_motion`]) e o modo do fundo ([`toolbox_core::Config::backdrop_mode`]:
/// o do tema vence o `menu_backdrop` geral). O modo vai ao lado do tema, sem mexer nele:
/// mudar só o fundo não refaz a pílula de um trabalho em andamento (o overlay compara o tema e
/// o movimento para decidir).
fn overlay_themes(
    config: &toolbox_core::Config,
    theme: &toolbox_core::theme::Theme,
    others: &[toolbox_core::theme::Theme],
    kde: Option<f32>,
) -> Vec<toolbox_linux::overlay::OverlayTheme> {
    std::iter::once(theme)
        .chain(others)
        .map(|t| {
            (
                t.clone(),
                effective_motion(config, t, kde),
                config.backdrop_mode(t),
            )
        })
        .collect()
}

/// A configuração do menu de "Testar na tela": a salva com as preferências globais em
/// edição que vieram com o tema (`None`: a salva, como numa versão anterior das
/// configurações).
fn theme_test_config(
    config: &toolbox_core::Config,
    preferences: Option<&toolbox_core::config::MotionPreferences>,
) -> toolbox_core::Config {
    preferences.map_or_else(|| config.clone(), |p| config.with_motion_preferences(p))
}

/// Movimento de `theme` com o "Reduzir movimento" do KDE (`kde`) aplicado ao tempo, se a
/// configuração o respeita. O KDE em 0 vence qualquer velocidade.
fn effective_motion(
    config: &toolbox_core::Config,
    theme: &toolbox_core::theme::Theme,
    kde: Option<f32>,
) -> toolbox_core::theme::MotionSettings {
    let mut motion = config.motion_settings(theme);
    if config.respect_reduced_motion {
        motion.time_scale *= kde.unwrap_or(1.0);
    }
    motion
}

fn main() -> ExitCode {
    // Antes de tudo: no modo hook, nada pode impedir o texto de voltar ao Handy.
    if std::env::args_os()
        .next()
        .is_some_and(|a| hook::is_hook_invocation(&a))
    {
        return hook_mode();
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == toolbox_linux::file_tools::WORKER_MODE)
    {
        return toolbox_linux::file_tools::child_entry();
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == toolbox_linux::capture::WORKER_MODE)
    {
        return toolbox_linux::capture::child_entry();
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == toolbox_linux::isolated::THUMB_MODE)
    {
        return toolbox_linux::isolated::thumbnail_child_entry();
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    // Os autotestes procuram este marcador no executável em uso de cada daemon da sessão.
    // Mantém a string no executável mesmo quando o nível debug é removido da compilação.
    let fixture_guard_marker = std::hint::black_box("toolbox-fixture-guard-v1");
    tracing::debug!("{fixture_guard_marker}");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => run(Devices::Real),
        // Teste de desempenho: não abre mouse nem `/dev/uinput`.
        ["--no-devices"] => run(Devices::None),
        ["ctl", cmd] => ctl(cmd),
        ["ctl", "estudio-aplicar", tool] => studio_apply(tool),
        ["ctl", "dictate", mode] => ctl(&format!("dictate {mode}")),
        ["doctor"] => doctor::run(false),
        ["doctor", "--json"] => doctor::run(true),
        ["portal-check", mode] => match toolbox_linux::capture::manual_portal_check(mode) {
            Ok(()) => {
                println!("Portal respondeu; clipboard e arquivos preservados.");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{}", error.message());
                ExitCode::FAILURE
            }
        },
        ["pin-check"] => match toolbox_linux::pin::manual_pin_check(None) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("pin-check falhou: {error}");
                ExitCode::FAILURE
            }
        },
        ["pin-check", path] => match toolbox_linux::pin::manual_pin_check(Some(path.as_ref())) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("pin-check falhou: {error}");
                ExitCode::FAILURE
            }
        },
        ["init-config"] => init_config(),
        ["handy-hook", cmd @ ("install" | "uninstall" | "status")] => handy_hook(cmd),
        ["chatgpt", cmd @ ("login" | "status" | "logout")] => chatgpt_cli::run(cmd, false),
        ["chatgpt", "login", "--reset"] => chatgpt_cli::run("login", true),
        ["eval-dictation", ref rest @ ..] => eval::run(rest),
        ["-h" | "--help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Grava `config.toml` comentado; um arquivo existente fica intacto (sai com sucesso).
fn init_config() -> ExitCode {
    let Some(path) = settings::config_path() else {
        eprintln!("sem XDG_CONFIG_HOME nem HOME absolutos");
        return ExitCode::FAILURE;
    };
    match settings::init_config(&path) {
        Ok(settings::Init::Created) => {
            println!("criado: {}", path.display());
            ExitCode::SUCCESS
        }
        Ok(settings::Init::AlreadyExists) => {
            println!("já existe, não alterado: {}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            ExitCode::FAILURE
        }
    }
}

/// Modo hook do Handy: sempre sai com 0; o motivo de uma queda para o original vai ao stderr
/// (sem o texto).
fn hook_mode() -> ExitCode {
    let socket = ipc::hook_socket_path().ok();
    let outcome = hook::run_hook(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        socket.as_deref(),
        hook::HOOK_DEADLINE,
    );
    match outcome {
        hook::Outcome::Original(why) => {
            eprintln!("toolboxd (hook): texto original devolvido: {why}");
        }
        hook::Outcome::WindowSuppressed(why) => {
            eprintln!("toolboxd (hook): fala de janela suprimida após erro: {why}");
        }
        hook::Outcome::Daemon | hook::Outcome::Empty => {}
    }
    ExitCode::SUCCESS
}

/// `toolboxd handy-hook install|uninstall|status`, sobre o binário em execução.
fn handy_hook(cmd: &str) -> ExitCode {
    let Some(data) = hook::data_home() else {
        eprintln!("sem XDG_DATA_HOME nem HOME absolutos");
        return ExitCode::FAILURE;
    };
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("caminho deste binário: {e}");
            return ExitCode::FAILURE;
        }
    };
    let path = hook::hook_path(&data);
    let result = match cmd {
        "install" => hook::install(&path, &exe),
        "uninstall" => hook::uninstall(&path, &exe),
        _ => hook::status(&path, &exe),
    };
    match result {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

fn ctl(cmd: &str) -> ExitCode {
    if let Err(e) = ipc::parse_command(cmd) {
        eprintln!("{e}");
        return ExitCode::from(2);
    }
    // O daemon recarrega depois de responder "ok" e, se o arquivo for inválido, só avisa na
    // bandeja e mantém o anterior. Validar aqui dá o erro a quem pediu o reload.
    if cmd.trim() == "reload"
        && let Some(path) = settings::config_path()
        && let Err(e) = settings::load(&path)
    {
        eprintln!(
            "reload recusado, a configuração anterior continua: {}",
            e.summary()
        );
        return ExitCode::FAILURE;
    }
    match ipc::socket_path().and_then(|p| ipc::send(&p, cmd)) {
        Ok(r) if r == "ok" => {
            println!("{r}");
            ExitCode::SUCCESS
        }
        Ok(r) => {
            eprintln!("{r}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `toolboxd ctl estudio-aplicar <id>`: lê o clipboard aqui, roda a ferramenta e entrega o
/// resultado ao daemon, que o mantém no clipboard depois que este processo sai.
fn studio_apply(tool: &str) -> ExitCode {
    let result = krunner::apply(
        &toolbox_core::studio::ToolRef(tool.to_owned()),
        toolbox_linux::selection::read_clipboard_text,
        |text| match ipc::socket_path().and_then(|p| ipc::send_copy(&p, text)) {
            Ok(reply) if reply == "ok" => Ok(()),
            Ok(reply) => Err(reply),
            Err(e) => Err(e.to_string()),
        },
    );
    match result {
        Ok(()) => {
            println!("ok");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", e.message());
            ExitCode::FAILURE
        }
    }
}

/// O que o serviço do KRunner faz: busca no menu em vigor e, na escolha, manda a ação ao laço
/// ou aplica a ferramenta no clipboard numa thread própria (a chamada D-Bus volta já).
struct RunnerBridge {
    menus: Arc<Mutex<krunner::Menus>>,
    events: Sender<DaemonEvent>,
    copy: Option<ipc::StudioCopy>,
    activity: activity::Activity,
}

impl toolbox_linux::krunner::Runner for RunnerBridge {
    fn matches(&self, query: &str) -> Vec<toolbox_linux::krunner::RunnerMatch> {
        let menus = self.menus.lock().unwrap_or_else(PoisonError::into_inner);
        krunner::matches(&menus, query)
            .into_iter()
            .map(|f| toolbox_linux::krunner::RunnerMatch {
                id: f.id,
                title: f.title,
                subtitle: f.subtitle.to_owned(),
                icon: f.icon,
                relevance: f.relevance,
            })
            .collect()
    }

    fn run(&self, id: &str) {
        let target = {
            let menus = self.menus.lock().unwrap_or_else(PoisonError::into_inner);
            krunner::resolve(&menus, id)
        };
        match target {
            Some(krunner::Target::Action(action, theme)) => {
                let _ = self
                    .events
                    .send(DaemonEvent::RunMenuAction { action, theme });
            }
            Some(krunner::Target::Studio(tool)) => {
                let copy = self.copy.clone();
                let activity = self.activity.pinned();
                let spawned = std::thread::Builder::new()
                    .name("toolbox-krunner".into())
                    .spawn(move || {
                        let result = krunner::apply(
                            &tool,
                            toolbox_linux::selection::read_clipboard_text,
                            |text| match &copy {
                                Some(copy) => (copy.0)(text),
                                None => Err("clipboard indisponível".into()),
                            },
                        );
                        match result {
                            Ok(()) => activity.inform("Estúdio: resultado copiado".into()),
                            Err(e) => {
                                tracing::warn!(source = "krunner", kind = e.kind(), "ferramenta");
                                activity.fail(format!("Estúdio: {}", e.message()));
                            }
                        }
                    });
                if let Err(e) = spawned {
                    tracing::warn!(source = "krunner", error = %e, "sem thread");
                }
            }
            None => tracing::warn!(source = "krunner", "resultado que não vale mais"),
        }
    }
}

/// Integrações opcionais: a falha de uma na partida desliga só aquele recurso.
struct Parts {
    input: Option<InputHandle>,
    /// Leitura do controle (gamepad); grab só com o menu do controle aberto (`block_game`).
    /// Vale também sem a captura do mouse.
    gamepad: Option<GamepadHandle>,
    overlay: Option<OverlayHandle>,
    kwin: Option<KwinHandle>,
    tray: Option<TrayHandle>,
    watcher: Option<ConfigWatcher>,
    /// Histórico de clipboard (sem ele, ou sem o protocolo no compositor, segue sem histórico).
    clip: Option<ClipService>,
    worker: Worker,
    /// Teclado virtual, para o atalho segurado pelo botão.
    keys: Arc<Keys>,
}

impl std::fmt::Debug for Parts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parts")
            .field("input", &self.input.is_some())
            .field("gamepad", &self.gamepad.is_some())
            .field("overlay", &self.overlay.is_some())
            .field("kwin", &self.kwin.is_some())
            .field("tray", &self.tray.is_some())
            .field("watcher", &self.watcher.is_some())
            .field("clip", &self.clip.is_some())
            .finish_non_exhaustive()
    }
}

fn optional<T>(what: &str, r: std::io::Result<T>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::error!(error = %e, "{what} indisponível; seguindo sem esse recurso");
            None
        }
    }
}

/// O KWin identifica o layer-shell pelo PID. Publique o destino antes de acordar quem cola.
fn update_app_focus(gate: &FocusGate, window: &WindowInfo, publish: impl FnOnce(&str)) {
    let own = window.pid == Some(std::process::id());
    if own {
        gate.hold();
    }
    publish(&window.app_id);
    if !own {
        gate.release();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Devices {
    Real,
    /// Sem captura do mouse e sem teclado virtual.
    None,
}

fn run(devices: Devices) -> ExitCode {
    if devices == Devices::None {
        tracing::warn!("--no-devices: sem captura do mouse e sem teclado virtual (só para teste)");
    }
    let (tx, rx) = channel::<DaemonEvent>();

    // Antes de qualquer outra thread: elas herdam a máscara de sinais.
    let sig_tx = tx.clone();
    if let Err(e) = toolbox_linux::signals::forward_termination(move |sig| {
        tracing::info!(sinal = sig, "sinal de término recebido");
        let _ = sig_tx.send(DaemonEvent::Ctl(toolbox_core::CtlCommand::Quit));
    }) {
        tracing::error!(error = %e, "não foi possível tratar SIGINT/SIGTERM");
        return ExitCode::FAILURE;
    }

    let Some(cfg_path) = settings::config_path() else {
        tracing::error!("nem XDG_CONFIG_HOME nem HOME definidos");
        return ExitCode::FAILURE;
    };
    let config = match settings::load(&cfg_path) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "configuração inválida; corrija e inicie de novo");
            return ExitCode::from(3);
        }
    };
    tracing::info!(path = %cfg_path.display(), "configuração carregada");
    log_config_warnings(&config);
    let (mut theme, mut menu_themes, mut history_theme) = log_theme(&cfg_path, &config);

    // "Há um menu aberto" e "o overlay está de pé", publicados pelo laço para a IPC responder
    // o `test-theme` e o `menu`.
    let menu_open = Arc::new(AtomicBool::new(false));
    let overlay_up = Arc::new(AtomicBool::new(true));
    let mut server = match ipc::socket_path()
        .and_then(|p| ipc::Server::bind(&p))
        .map(|s| {
            s.with_themes_dir(settings::themes_dir(&cfg_path))
                .with_menu_flag(menu_open.clone())
                .with_overlay_flag(overlay_up.clone())
        }) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "IPC indisponível");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = server.spawn(tx.clone()) {
        tracing::error!(error = %e, "thread da IPC");
        return ExitCode::FAILURE;
    }
    // Ler o estado do logind antes de iniciar a captura e o hook.
    let initial_session = session::start(session::system_connection, &tx);
    let initially_paused = !initial_session.is_empty();
    let session_epoch = Arc::new(AtomicU64::new(u64::from(initially_paused)));

    // Ditado com modo: fila de sessões + reescrita, atrás do hook do Handy.
    let dictation = Arc::new(dictation::Dictation::new(
        config.dictation.clone(),
        dictation::RealProviders,
    ));
    // Histórico de clipboard: lê o disco (se `persist`) antes do hook, que avisa o histórico da
    // seleção transitória do ditado. O monitor do compositor liga mais abaixo.
    let mut clip = optional(
        "histórico de clipboard",
        ClipService::start(config.clipboard.clone(), clip_store::default_dir()),
    );
    // Estúdio: o texto copiado na janela chega pela IPC e fica oferecido pelo monitor do
    // compositor, que continua vivo depois que a janela fecha.
    let mut studio_copy = None;
    if let Some(transient) = clip.as_ref().map(ClipService::transient) {
        let copy = ipc::StudioCopy(Arc::new(move |text: &str| {
            let monitor = transient
                .monitor()
                .ok_or_else(|| "clipboard indisponível".to_owned())?;
            monitor
                .set_selection(
                    toolbox_linux::clipboard::SelectionContent::text(text),
                    Duration::from_secs(1),
                )
                .map_err(|e| format!("o compositor não aceitou ({:?})", e.kind()))
        }));
        studio_copy = Some(copy.clone());
        let _ = server.studio_copy_slot().set(copy);
    }
    // Hook do Handy: opcional. Sem ele, o hook instalado devolve o texto original.
    let handler: Arc<dyn hook::HookHandler> = Arc::new(ClipAwareHook {
        dictation: Arc::clone(&dictation),
        session_epoch: Arc::clone(&session_epoch),
        clip: clip.as_ref().map(ClipService::transient),
    });
    let hook_server = optional(
        "socket do hook do Handy",
        ipc::hook_socket_path()
            .and_then(|p| {
                let s = hook::HookServer::bind(&p)?;
                dictation.set_window_marker(hook::window_marker_path(&p));
                Ok(s)
            })
            .and_then(|mut s| s.spawn(handler).map(|_| s)),
    );

    let keys = Arc::new(
        match (devices == Devices::Real).then(VirtualKeyboard::new) {
            Some(Ok(k)) => Keys::Virtual(k),
            Some(Err(e)) => {
                tracing::error!(error = %e, "teclado virtual indisponível; ações `keys` vão falhar");
                Keys::None(NoKeyboard)
            }
            None => Keys::None(NoKeyboard),
        },
    );
    let app_focus = Arc::new(FocusGate::new());
    // Fase 3, Task 1: IA no texto selecionado (thread própria por pedido).
    let text_tools = text_tools::TextTools::new(
        config.dictation.clone(),
        dictation::RealProviders,
        clip.as_ref().map(ClipService::transient),
        Arc::clone(&keys) as text_tools::SharedKeySink,
        Arc::clone(&app_focus),
    );
    // Janela do histórico: conecta ao compositor só na primeira abertura.
    let notices = clip_ui::NoticeSlot::default();
    if let Some(c) = &clip {
        c.set_terminal_apps(&config.dictation.terminal_apps);
    }
    let capture = capture_tools(clip.as_ref().map(ClipService::transient));
    capture.set_chatgpt_consent(config.dictation.chatgpt_consent());
    capture.set_ai_error_text(Arc::new(|e| dictation::failure_cause(e, true)));
    let screen_ask_dictation = Arc::clone(&dictation);
    capture.set_screen_ask_voice(Arc::new(move || screen_ask_dictation.voice_card_port()));
    // Pílula de "processando" e ícone da bandeja; overlay e bandeja se ligam a ela mais abaixo.
    let activity = activity::Activity::default();
    let pin_activity = activity.clone();
    capture.set_pin_notice(Arc::new(move |res| match res {
        Ok(msg) => pin_activity.inform(msg),
        Err(msg) => pin_activity.fail(msg),
    }));
    capture.set_pin_events(tx.clone());
    capture.set_pin_themes(&theme, &menu_themes.as_slice().into());
    dictation.set_activity(activity.clone());
    dictation.set_session_epoch(Arc::clone(&session_epoch));
    dictation.set_selection_port(
        clip.as_ref().map(ClipService::transient),
        Arc::clone(&keys) as text_tools::SharedKeySink,
        Arc::clone(&app_focus),
    );
    dictation.set_preview(config.text_ai.preview);
    dictation.set_theme(&theme);
    text_tools.set_activity(activity.clone());
    text_tools.set_preview(config.text_ai.preview);
    let mut clip_ui = clip_ui::ClipUi::new(
        clip.as_ref().map(ClipService::access),
        notices.clone(),
        Arc::clone(&app_focus),
    );
    clip_ui.set_activity(activity.clone());
    let backend = Real {
        handy: Handy::new(config.handy.binary.clone()),
        keys: SharedKeys(Arc::clone(&keys)),
        file_notices: notices.clone(),
        capture: capture.clone(),
        clip: clip_ui,
        clip_transient: clip.as_ref().map(ClipService::transient),
        text: text_tools.clone(),
        activity: activity.clone(),
        media: toolbox_linux::media::MediaController::new(),
        window_themes: Default::default(),
    };
    let worker = match Worker::spawn(backend, Arc::clone(&dictation), tx.clone()) {
        Ok(w) => w,
        Err(e) => {
            tracing::error!(error = %e, "thread de trabalho");
            return ExitCode::FAILURE;
        }
    };
    if let Some(jobs) = worker.sender() {
        dictation.set_original_jobs(jobs);
    }
    worker.send(Job::ClipTheme(
        Box::new(theme.clone()),
        menu_themes.as_slice().into(),
        history_theme.clone().map(Box::new),
    ));
    worker.send(Job::Snippets(config.snippets.as_slice().into()));
    let mut warnings = Warnings::default();
    if let Some(c) = clip.as_mut()
        && let Err(e) = c.start_monitor()
    {
        tracing::warn!(error = %e, "histórico de clipboard desligado");
        warnings.clip = Some(clip_warning(&e));
    }
    // O overlay sobe antes da captura: sem ele (sem Wayland ou sem layer-shell, isto é, fora do
    // KDE Plasma Wayland) o clique longo não abriria o menu, e capturar o mouse só o pioraria.
    let overlay = optional("menu radial (overlay)", OverlayHandle::spawn(tx.clone()));
    let capture_block = if devices == Devices::Real {
        capture_blocker(
            std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()),
            overlay.is_some(),
        )
    } else {
        None
    };
    if let Some(reason) = capture_block {
        tracing::warn!(
            motivo = reason,
            "mouse NÃO capturado: o menu radial precisa do KDE Plasma em Wayland; os botões \
             seguem com o sistema (detalhes em `toolboxd doctor`)"
        );
        warnings.capture = Some(CAPTURE_OFF_WARNING.to_owned());
    }
    let mut parts = Parts {
        // Sem /dev/uinput não há captura segura; o daemon segue (IPC, menu por ctl) e avisa.
        input: (devices == Devices::Real && capture_block.is_none())
            .then(|| {
                InputHandle::spawn_with_suspension(&config.input, tx.clone(), initially_paused)
            })
            .and_then(|r| optional("captura do mouse", r)),
        gamepad: optional(
            "leitura do controle (gamepad)",
            GamepadHandle::spawn_with_mouse(
                config.gamepad.enabled,
                pad_settings(&config),
                config.gamepad.mouse.clone(),
                tx.clone(),
            ),
        )
        .inspect(|g| g.set_block_game(config.gamepad.block_game)),
        overlay,
        kwin: optional("ponte KWin", KwinHandle::spawn(tx.clone())),
        tray: optional(
            "ícone na bandeja",
            TrayHandle::spawn(tx.clone(), cfg_path.clone()),
        ),
        // A pasta precisa existir (`toolboxd init-config` a cria); sem ela, só o reload manual.
        watcher: optional(
            "recarga automática da configuração",
            ConfigWatcher::spawn(&cfg_path, tx.clone()),
        ),
        clip,
        worker,
        keys,
    };
    if let Some(g) = &parts.gamepad {
        pad_mouse_hold::install(pad_mouse_hold::PadMouseHold::new(
            Arc::new(g.mouse_port()),
            config.gamepad.mouse.auto,
        ));
    }
    show_warnings(&parts, &warnings);
    overlay_up.store(parts.overlay.is_some(), Ordering::Release);

    if let Some(t) = &parts.tray {
        dictation.set_notifier(t.notifier());
        notices.set(t.notifier());
        text_tools.set_notifier(t.notifier());
        activity.set_tray(t.notifier());
    }
    if let Some(o) = &parts.overlay {
        // Menu e pílulas no tema em vigor desde o início (as fontes são lidas agora, não na
        // primeira abertura).
        send_themes(o, &config, &theme, &menu_themes);
        o.set_descriptions(config.show_descriptions);
        o.set_pad_close_button(pad_settings(&config).close_button());
        match o.pill() {
            Ok(pill) => activity.set_pill(pill),
            Err(e) => tracing::warn!(error = %e, "pílula de processamento indisponível"),
        }
    }

    // Busca do KRunner: sem o serviço (sem D-Bus, nome ocupado) o resto segue igual.
    let runner_menus = Arc::new(Mutex::new(krunner::Menus::from(&config)));
    let _krunner = optional(
        "busca do KRunner",
        toolbox_linux::krunner::KrunnerHandle::spawn(Arc::new(RunnerBridge {
            menus: Arc::clone(&runner_menus),
            events: tx.clone(),
            copy: studio_copy,
            activity: activity.clone(),
        })),
    );

    let (mut state, effects) = State::new(config);
    for ev in initial_session {
        // Captura e hook já nascem pausados, sem menu ou ditado anterior para cancelar.
        state.handle(ev);
    }
    for e in &effects {
        execute(e, &parts);
    }
    let mut shown = state.indicator();
    show(&parts, shown);
    // Cache sob demanda de `.desktop` para o seletor radial de janelas (sem vigiar pastas).
    let mut desktop_apps = toolbox_linux::desktop_apps::DesktopAppCache::new();
    // Retenção do clique curto pedida à captura (ditado em modo alternância gravando).
    let mut captured = false;
    // Tema das pílulas já mandado ao overlay (`None`: o geral).
    let mut pill_theme: Option<String> = None;
    // Prazo do "Testar na tela": só existe com o teste aberto (o laço espera com prazo só
    // então). `closing`: o menu já foi mandado fechar e falta o `Cancelled` do overlay.
    let mut theme_test: Option<ThemeTestDeadline> = None;
    tracing::info!("toolboxd pronto");

    'main: loop {
        let next = match theme_test {
            Some(t) => match rx.recv_timeout(t.at.saturating_duration_since(Instant::now())) {
                Ok(ev) => Some(ev),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            },
        };
        let mut queue = match next {
            Some(ev) => {
                match &ev {
                    DaemonEvent::IntegrationError { source, message } => {
                        tracing::warn!(source, %message, "erro de integração");
                        // O laço do overlay acabou (Wayland caiu): a IPC passa a responder
                        // "overlay indisponível" já, sem esperar um menu falhar ao abrir.
                        if *source == "overlay"
                            && parts.overlay.as_ref().is_some_and(|o| !o.is_running())
                        {
                            overlay_up.store(false, Ordering::Release);
                        }
                    }
                    // Só o app_id e a tela cheia: nunca o título da janela.
                    DaemonEvent::ActiveWindow(w) => {
                        tracing::debug!(app_id = %w.app_id, fullscreen = w.fullscreen, "janela ativa");
                        // Sobre um jogo em tela cheia, o menu não pega o teclado dele.
                        if let Some(overlay) = &parts.overlay {
                            overlay.set_fullscreen(w.fullscreen);
                        }
                        let own = w.pid == Some(std::process::id());
                        update_app_focus(&app_focus, w, |app_id| {
                            dictation.set_window(app_id, w.pid, w.window_id.as_deref(), own);
                            text_tools.set_app(app_id);
                            if let Some(c) = &parts.clip {
                                c.set_app(app_id);
                            }
                        });
                    }
                    _ => {}
                }
                state.handle(ev)
            }
            // Venceu o prazo do teste: primeiro fecha o menu; se o `Cancelled` não vier a
            // tempo (overlay travado ou ausente), encerra o teste mesmo assim.
            None => match theme_test.take() {
                Some(ThemeTestDeadline { closing: false, .. }) => {
                    theme_test = Some(ThemeTestDeadline {
                        at: Instant::now() + THEME_TEST_CLOSE_GRACE,
                        closing: true,
                    });
                    state.theme_test_expired()
                }
                _ => state.end_theme_test(),
            },
        };
        // Antes de mandar o trabalho, na mesma fila: as pílulas dele (até o aviso de conclusão)
        // saem no tema do gesto que o criou, mesmo que outro gesto venha antes de ele acabar.
        if state.pill_theme() != pill_theme.as_deref() {
            pill_theme = state.pill_theme().map(str::to_owned);
            parts
                .worker
                .send(Job::PillTheme(pill_theme.as_deref().map(Arc::from)));
        }
        // O ditado escolhido não passa por `Job::Run`: a thread o lembra por aqui.
        if let Some(a) = state.take_chosen() {
            parts.worker.send(Job::Remember(a));
        }
        while !queue.is_empty() {
            for e in std::mem::take(&mut queue) {
                match e {
                    Effect::Quit => break 'main,
                    Effect::OpenThemeTest {
                        theme: test,
                        preferences,
                        menu,
                        generation,
                    } => {
                        // O tema em teste vale como o geral, no menu inteiro; as gavetas com
                        // tema próprio continuam com o delas. As preferências em edição valem
                        // só para este menu.
                        let config = theme_test_config(state.config(), preferences.as_ref());
                        let opened = parts.overlay.as_ref().is_some_and(|o| {
                            send_themes(o, &config, &test, &menu_themes);
                            o.open(menu, OpenMode::Click, None, generation)
                        });
                        if opened {
                            tracing::info!("testando tema na tela");
                            theme_test = Some(ThemeTestDeadline {
                                at: Instant::now() + logic::THEME_TEST,
                                closing: false,
                            });
                        } else {
                            tracing::warn!("teste de tema pedido, mas o overlay está indisponível");
                            overlay_up.store(false, Ordering::Release);
                            queue.extend(state.menu_unavailable(generation));
                        }
                    }
                    Effect::OpenMenu {
                        held,
                        menu,
                        theme,
                        generation,
                    } => {
                        let mode = if held {
                            OpenMode::HeldButton
                        } else {
                            OpenMode::Click
                        };
                        tracing::debug!(?mode, generation, "abrindo o menu");
                        let opened = parts
                            .overlay
                            .as_ref()
                            .is_some_and(|o| o.open(menu, mode, theme, generation));
                        // Sem overlay nenhum desfecho viria: o menu fecha já no estado (o
                        // `LongEnd` não solta nada e o `test-theme` não ouve "menu aberto").
                        if !opened {
                            tracing::warn!("menu pedido, mas o overlay está indisponível");
                            overlay_up.store(false, Ordering::Release);
                            queue.extend(state.menu_unavailable(generation));
                        }
                    }
                    Effect::OpenPadMenu {
                        menu,
                        theme,
                        generation,
                    } => {
                        tracing::debug!(generation, "abrindo o menu do controle");
                        let opened = parts
                            .overlay
                            .as_ref()
                            .is_some_and(|o| o.pad_open(menu, theme, generation));
                        if !opened {
                            tracing::warn!("menu pedido, mas o overlay está indisponível");
                            overlay_up.store(false, Ordering::Release);
                            queue.extend(state.menu_unavailable(generation));
                        }
                    }
                    Effect::OpenWindowSwitcher {
                        switcher,
                        theme,
                        generation,
                        pad,
                    } => {
                        let list = parts.kwin.as_ref().map(KwinHandle::list_windows);
                        let opened = open_window_switcher(
                            list,
                            &mut desktop_apps,
                            &activity,
                            &mut state,
                            generation,
                            switcher,
                            |menu, mode, mru_release_target| {
                                let ok = parts.overlay.as_ref().is_some_and(|o| {
                                    if pad {
                                        // Sem "janela anterior ao soltar": soltar sem destaque
                                        // cancela.
                                        o.pad_switcher_open(menu, mode, theme, generation)
                                    } else {
                                        o.mru_open(
                                            menu,
                                            mode,
                                            theme,
                                            generation,
                                            mru_release_target,
                                        )
                                    }
                                });
                                if !ok {
                                    tracing::warn!(
                                        "seletor de janelas pedido, mas o overlay está indisponível"
                                    );
                                    overlay_up.store(false, Ordering::Release);
                                }
                                ok
                            },
                        );
                        if !opened {
                            queue.extend(state.menu_unavailable(generation));
                        }
                    }
                    Effect::FocusWindow { id, bring_to_mouse } => {
                        let result = parts
                            .kwin
                            .as_ref()
                            .map(|kwin| kwin.activate_window(&id, bring_to_mouse));
                        report_focus_window(result, &activity);
                    }
                    // Fecha (pedido normal, como o X da barra) e manda ao seletor a lista nova.
                    // Espera a janela sumir por um prazo curto; nunca registra títulos.
                    Effect::CloseWindow {
                        id,
                        generation,
                        switcher,
                    } => {
                        let effects = close_from_switcher(
                            parts.kwin.as_ref(),
                            &id,
                            &mut desktop_apps,
                            &activity,
                            &mut state,
                            generation,
                            switcher,
                            |update| {
                                let ok = parts.overlay.as_ref().is_some_and(|o| match update {
                                    Some((menu, renewed)) => {
                                        o.update_switcher(menu, generation, renewed)
                                    }
                                    // Lista vazia: o `Cancelled` do overlay fecha o estado.
                                    None => {
                                        o.close();
                                        o.is_running()
                                    }
                                });
                                if !ok {
                                    overlay_up.store(false, Ordering::Release);
                                }
                                ok
                            },
                        );
                        queue.extend(effects);
                    }
                    Effect::EndThemeTest => {
                        theme_test = None;
                        // Todos os temas de volta (geral, botões e gavetas), não só o geral.
                        // O `Cancelled` que encerra o teste sai no início da animação de
                        // fechar: o overlay guarda estes temas e só os aplica no fim dela, e a
                        // pílula visível só é refeita se o tema dela mudou.
                        if let Some(o) = &parts.overlay {
                            send_themes(o, state.config(), &theme, &menu_themes);
                        }
                    }
                    Effect::ReloadConfig => match settings::load(&cfg_path) {
                        Ok(c) => {
                            activity.clear();
                            tracing::info!("configuração recarregada");
                            log_config_warnings(&c);
                            (theme, menu_themes, history_theme) = log_theme(&cfg_path, &c);
                            // Com um teste de tema aberto, os temas novos entram no fim do teste.
                            if let Some(o) = &parts.overlay {
                                if theme_test.is_none() {
                                    send_themes(o, &c, &theme, &menu_themes);
                                }
                                o.set_descriptions(c.show_descriptions);
                                o.set_pad_close_button(pad_settings(&c).close_button());
                            }
                            parts.worker.send(Job::ClipTheme(
                                Box::new(theme.clone()),
                                menu_themes.as_slice().into(),
                                history_theme.clone().map(Box::new),
                            ));
                            parts
                                .worker
                                .send(Job::Snippets(c.snippets.as_slice().into()));
                            warnings.config = None;
                            let preview = c.text_ai.preview;
                            if let Some(g) = &parts.gamepad {
                                g.set_config(c.gamepad.enabled, pad_settings(&c));
                                g.set_block_game(c.gamepad.block_game);
                                g.set_mouse_config(c.gamepad.mouse.clone());
                            }
                            pad_mouse_hold::set_auto(c.gamepad.mouse.auto);
                            *runner_menus.lock().unwrap_or_else(PoisonError::into_inner) =
                                (&c).into();
                            queue.extend(state.apply_config(c));
                            dictation.set_config(state.dictation());
                            dictation.set_preview(preview);
                            dictation.set_theme(&theme);
                            text_tools.set_config(state.dictation());
                            text_tools.set_preview(preview);
                            capture.set_chatgpt_consent(state.dictation().chatgpt_consent());
                            if let Some(clip) = parts.clip.as_mut() {
                                clip.set_terminal_apps(&state.dictation().terminal_apps);
                                warnings.clip = match clip.set_config(state.clipboard().clone()) {
                                    Ok(()) => None,
                                    Err(e) => {
                                        tracing::warn!(error = %e, "histórico de clipboard desligado");
                                        Some(clip_warning(&e))
                                    }
                                };
                            }
                            show_warnings(&parts, &warnings);
                        }
                        Err(e) => {
                            // Só a linha-resumo: o erro do TOML traz um trecho do arquivo.
                            tracing::error!(
                                error = %e.summary(),
                                "reload recusado; mantida a configuração anterior"
                            );
                            warnings.config = Some(warning_text(&e));
                            show_warnings(&parts, &warnings);
                        }
                    },
                    Effect::SetSessionPaused(paused) => {
                        session_epoch.fetch_add(1, Ordering::AcqRel);
                        dictation.on_session_epoch_changed();
                        if paused && let Some(kwin) = &parts.kwin {
                            kwin.cancel_window_switch();
                        }
                        if let Some(input) = &parts.input {
                            input.set_suspended(paused);
                        }
                    }
                    // Cancelar o ditado também aborta a reescrita, já (sem esperar a fila).
                    Effect::CancelDictation | Effect::RunAction(Action::DictationCancel) => {
                        dictation.abort_rewrite();
                        execute(&e, &parts);
                    }
                    other => execute(&other, &parts),
                }
            }
        }
        // A captura retém o clique curto só enquanto há ditado em modo alternância.
        let capture = state.click_capture();
        if capture != captured {
            captured = capture;
            tracing::debug!(reter = capture, "retenção do clique curto dos laterais");
            if let Some(h) = &parts.input {
                h.set_click_capture(capture);
            }
        }
        menu_open.store(state.menu_open(), Ordering::Release);
        // A bandeja acompanha pausa/bloqueio, sem repetir o mesmo estado.
        let now = state.indicator();
        if now != shown {
            shown = now;
            show(&parts, now);
        }
    }

    // Antes do `server`, que solta o `toolbox.lock`: uma nova instância poderia criar o seu
    // socket de hook e este `Drop` o apagaria.
    drop(hook_server);
    capture.close_pins();
    capture.close_screen_ask();
    shutdown(parts, server);
    ExitCode::SUCCESS
}

/// Quanto o laço espera o `Cancelled` do menu de teste depois de mandá-lo fechar.
const THEME_TEST_CLOSE_GRACE: Duration = Duration::from_secs(2);

/// Prazo pendente do "Testar na tela".
#[derive(Debug, Clone, Copy)]
struct ThemeTestDeadline {
    at: Instant,
    /// O menu já foi mandado fechar.
    closing: bool,
}

/// Encerramento ordenado. O `CloseMenu` e o `CancelDictation` já foram executados (o `State`
/// os põe antes do `Quit`); aqui: esperar a fila de trabalho (o cancelamento), soltar o grab,
/// descarregar o KWin e fechar o overlay, tudo dentro de `SHUTDOWN_BUDGET`.
fn shutdown(parts: Parts, server: ipc::Server) {
    let deadline = Instant::now() + SHUTDOWN_BUDGET;
    let Parts {
        input,
        gamepad,
        overlay,
        kwin,
        tray,
        watcher,
        clip,
        worker,
        keys,
    } = parts;
    // Primeiro o mouse, e sem log antes: um stderr travado não pode adiar a soltura.
    if let Some(h) = input {
        h.shutdown(); // solta o grab ou encerra o processo (até 2 s, ver `toolbox_linux::input`)
    }
    tracing::info!("encerrando");
    drop(watcher); // nada de reload durante o encerramento
    // Encerra a thread, que solta o grab do controle (e devolve o estado real). Com prazo: se o
    // laço travar, o watchdog solta o grab em 250 ms e o encerramento não fica pendurado.
    if let Some(g) = gamepad {
        drop_within("controle (gamepad)", g, deadline);
    }
    // O `Quit` já soltou o atalho segurado; de novo aqui para as outras saídas do laço.
    shortcut("soltar", keys.release_all());
    if let Some(c) = clip {
        c.end_sequence();
        // Para o monitor e grava o histórico pendente.
        drop_within("histórico de clipboard", c, deadline);
    }
    worker.finish(deadline);
    if let Some(k) = kwin {
        drop_within("ponte KWin", k, deadline);
    }
    if let Some(o) = overlay {
        drop_within("overlay", o, deadline);
    }
    if let Some(t) = tray {
        drop_within("ícone na bandeja", t, deadline);
    }
    drop(server); // apaga o socket
    if Instant::now() > deadline {
        tracing::warn!("encerramento passou do prazo");
    }
    tracing::info!("toolboxd encerrado");
}

/// Destrói `v` numa thread auxiliar e espera até `deadline`; se não der, abandona (o processo vai
/// sair e o kernel fecha o que sobrar).
fn drop_within<T: Send + 'static>(what: &'static str, v: T, deadline: Instant) {
    let (done_tx, done) = channel();
    let spawned = std::thread::Builder::new()
        .name("toolbox-drop".into())
        .spawn(move || {
            drop(v);
            let _ = done_tx.send(());
        });
    if let Err(e) = spawned {
        tracing::warn!(what, error = %e, "sem thread auxiliar; encerramento sem prazo");
        return;
    }
    let left = deadline.saturating_duration_since(Instant::now());
    if done.recv_timeout(left).is_err() {
        tracing::error!(what, "não encerrou no prazo; abandonado");
    }
}

fn show(parts: &Parts, i: Indicator) {
    if let Some(t) = &parts.tray {
        t.set_state(match i {
            Indicator::Active => TrayState::Active,
            Indicator::Paused => TrayState::Paused,
            Indicator::Blocked => TrayState::Blocked,
        });
    }
}

/// Texto curto do aviso de configuração recusada: a primeira linha do erro (linha e coluna, ou
/// a chave inválida), nunca o trecho do arquivo.
fn warning_text(e: &settings::LoadError) -> String {
    format!("Configuração inválida; mantida a anterior. {}", e.summary())
}

/// Avisos persistentes da bandeja: a configuração recusada e o histórico de clipboard
/// indisponível. Os dois dividem a linha de aviso.
#[derive(Debug, Default)]
struct Warnings {
    config: Option<String>,
    clip: Option<String>,
    /// Captura do mouse desligada por estar fora do KDE Plasma Wayland.
    capture: Option<String>,
}

const CAPTURE_OFF_WARNING: &str =
    "Mouse não capturado: o menu radial precisa do KDE Plasma em Wayland (veja toolboxd doctor)";

/// Por que não capturar o mouse, ou `None` para capturar. Sem Wayland (X11) ou sem o overlay do
/// menu (compositor sem layer-shell, como o GNOME), o clique longo não teria o que abrir e a
/// captura só atrasaria o clique curto.
fn capture_blocker(wayland_display: bool, overlay_up: bool) -> Option<&'static str> {
    if !wayland_display {
        Some("sem WAYLAND_DISPLAY: a sessão não é Wayland")
    } else if !overlay_up {
        Some("o compositor não oferece o layer-shell do menu radial")
    } else {
        None
    }
}

/// Avisos que não invalidam a configuração (modo antigo com id que agora é pronto...).
fn log_config_warnings(config: &toolbox_core::Config) {
    for w in config.dictation.warnings() {
        tracing::warn!(aviso = %w, "configuração do ditado");
    }
}

/// Resolve o tema do `config` (prontos e `themes/*.toml`) e os temas dos botões e das gavetas,
/// e registra o resultado. O menu, as pílulas e o histórico recebem o tema resolvido no início
/// e na recarga; o menu e as pílulas, também os outros.
fn log_theme(
    cfg_path: &std::path::Path,
    config: &toolbox_core::Config,
) -> (
    toolbox_core::theme::Theme,
    Vec<toolbox_core::theme::Theme>,
    Option<toolbox_core::theme::Theme>,
) {
    let (theme, others, history, errors) = settings::load_themes(cfg_path, config);
    for e in &errors {
        tracing::warn!(error = %e, "tema");
    }
    tracing::info!(
        tema = %theme.name,
        outros = others.len(),
        historico = history.as_ref().map(|t| t.name.as_str()),
        "tema em vigor"
    );
    (theme, others, history)
}

/// Mostra os avisos em vigor (ou limpa, se não há nenhum).
fn show_warnings(parts: &Parts, w: &Warnings) {
    if let Some(t) = &parts.tray {
        let all: Vec<&str> = [&w.capture, &w.config, &w.clip]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        t.set_warning((!all.is_empty()).then(|| all.join(" — ")));
    }
}

/// Aviso curto do histórico indisponível (o motivo vai só para o log).
fn clip_warning(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::Unsupported {
        clip_service::UNSUPPORTED_WARNING.to_owned()
    } else {
        "Histórico de clipboard indisponível (veja o log)".to_owned()
    }
}

/// Hook do Handy que avisa o histórico de clipboard do texto que o Handy vai pôr na seleção
/// para colar (e da restauração em seguida), para nenhum dos dois virar entrada.
struct ClipAwareHook {
    session_epoch: Arc<AtomicU64>,
    dictation: Arc<dictation::Dictation>,
    clip: Option<ClipTransient>,
}

/// O que o Handy cola quando o cliente do hook devolve o texto original (daemon sem resposta a
/// tempo): o original sem o `\n` final, que o Handy remove.
/// Fase 3, Task 3: a captura copia pelo monitor do histórico de clipboard, sem abrir outra
/// conexão ao compositor; sem histórico, abre a dela.
fn capture_tools(
    clip: Option<clip_service::ClipTransient>,
) -> toolbox_linux::capture::CaptureTools {
    let tools = match clip {
        Some(clip) => toolbox_linux::capture::CaptureTools::new(Arc::new(move || clip.monitor())),
        None => toolbox_linux::capture::CaptureTools::default(),
    };
    // Recorte, imagem fixada e cartão de pergunta pedem o modo mouse do controle.
    tools.set_pad_holds(toolbox_linux::capture::PadHolds {
        capture: pad_mouse_hold::factory(pad_mouse_hold::PadTool::Capture),
        pin: pad_mouse_hold::factory(pad_mouse_hold::PadTool::Pin),
        screen_ask: pad_mouse_hold::factory(pad_mouse_hold::PadTool::ScreenAsk),
    });
    tools
}

fn original_paste(text: &str) -> &str {
    text.strip_suffix('\n').unwrap_or(text)
}

impl hook::HookHandler for ClipAwareHook {
    fn transcription(&self, text: &str, deadline: Instant) -> String {
        self.reply(text, deadline).0
    }

    fn reply(&self, text: &str, deadline: Instant) -> (String, Option<hook::AfterReply>) {
        // Geração ímpar durante a pausa. Uma reescrita iniciada antes dela perde a
        // autorização de colar mesmo que o usuário já tenha voltado quando ela terminar.
        let epoch = self.session_epoch.load(Ordering::Acquire);
        if !epoch.is_multiple_of(2) {
            return (String::new(), None);
        }
        // Antes da reescrita, que pode passar do prazo do cliente: ele cai para o original.
        if let Some(c) = &self.clip {
            c.expect_any(&[original_paste(text)]);
        }
        let (out, candidate, custom_after) = self.dictation.transcribe_for_hook(text, deadline);
        if self.session_epoch.load(Ordering::Acquire) != epoch {
            return (String::new(), None);
        }
        if let Some(c) = &self.clip
            && !out.is_empty()
        {
            c.expect_any(&[&out, original_paste(text)]);
        }
        let after = custom_after.or_else(|| {
            candidate.and_then(|candidate| {
                let monitor = self.clip.as_ref()?.monitor()?;
                self.dictation.original_after_reply(
                    candidate,
                    monitor,
                    Arc::clone(&self.session_epoch),
                    epoch,
                )
            })
        });
        (out, after)
    }
}

/// Falha do atalho segurado: só o passo e o tipo do erro, nunca o combo.
fn shortcut(step: &'static str, result: std::io::Result<()>) {
    if let Err(e) = result {
        tracing::warn!(step, kind = ?e.kind(), "atalho segurado falhou");
    }
}

/// Monta e abre o menu radial de janelas a partir da resposta da ponte KWin (Task 12).
/// Em falha do KWin ou lista vazia, mostra aviso curto sem deixar estado preso.
fn open_window_switcher(
    kwin_list: Option<std::io::Result<Vec<toolbox_core::window_switcher::OpenWindow>>>,
    desktop_apps: &mut toolbox_linux::desktop_apps::DesktopAppCache,
    activity: &activity::Activity,
    state: &mut State,
    generation: u64,
    switcher: WindowSwitcher,
    open_overlay: impl FnOnce(toolbox_core::Menu, OpenMode, Option<Vec<usize>>) -> bool,
) -> bool {
    let windows = match kwin_list {
        Some(Ok(list)) => list,
        Some(Err(e)) => {
            tracing::warn!(
                source = "kwin",
                kind = ?e.kind(),
                "seletor de janelas: ponte KWin não respondeu"
            );
            activity.fail("Seletor de janelas: KWin não respondeu".to_owned());
            return false;
        }
        None => {
            tracing::warn!(
                source = "kwin",
                "seletor de janelas: ponte KWin indisponível"
            );
            activity.fail("Seletor de janelas: KWin indisponível".to_owned());
            return false;
        }
    };
    let Some((menu, mode)) = switcher_menu(&windows, desktop_apps, switcher) else {
        activity.inform("Nenhuma janela aberta".to_owned());
        return false;
    };
    state.set_open_menu(generation, menu.clone());
    let mru_release_target = toolbox_core::window_switcher::mru_previous_path(&menu, &windows);
    open_overlay(menu, mode, mru_release_target)
}

/// O que o fechamento pelo seletor usa do KWin: a ponte real ou, nos testes, uma falsa.
trait SwitcherWindows {
    fn close_window(&self, id: &str) -> std::io::Result<toolbox_linux::kwin::WindowClose>;
    fn list_windows(&self) -> std::io::Result<Vec<toolbox_core::window_switcher::OpenWindow>>;
}

impl SwitcherWindows for toolbox_linux::kwin::KwinHandle {
    fn close_window(&self, id: &str) -> std::io::Result<toolbox_linux::kwin::WindowClose> {
        toolbox_linux::kwin::KwinHandle::close_window(self, id)
    }
    fn list_windows(&self) -> std::io::Result<Vec<toolbox_core::window_switcher::OpenWindow>> {
        toolbox_linux::kwin::KwinHandle::list_windows(self)
    }
}

/// `Effect::CloseWindow`: pede ao KWin para fechar a janela `id` (pelo id interno, como o X da
/// barra de título) e manda ao seletor `generation` a lista nova, ou o fecha
/// ([`refresh_window_switcher`]). Sem KWin, nada fecha e o seletor fecha.
#[allow(clippy::too_many_arguments)] // Motivo: as mesmas partes do laço que `refresh_window_switcher` recebe, mais a ponte e o id.
fn close_from_switcher(
    kwin: Option<&impl SwitcherWindows>,
    id: &str,
    desktop_apps: &mut toolbox_linux::desktop_apps::DesktopAppCache,
    activity: &activity::Activity,
    state: &mut State,
    generation: u64,
    switcher: WindowSwitcher,
    update: impl FnOnce(Option<(toolbox_core::Menu, u64)>) -> bool,
) -> Vec<Effect> {
    let list = kwin.map(|kwin| {
        report_close_window(kwin.close_window(id), activity);
        kwin.list_windows()
    });
    refresh_window_switcher(
        list,
        desktop_apps,
        activity,
        state,
        generation,
        switcher,
        update,
    )
}

/// Depois de um pedido de fechar janela no seletor `generation`: a lista nova do KWin vai ao
/// seletor aberto (`update(Some((menu, geração nova)))`) ou, vazia ou sem KWin, o fecha
/// (`update(None)`). Um seletor que já fechou ou foi substituído não recebe nada. Devolve os
/// efeitos de fechamento se o overlay não aceitou o pedido (nenhum desfecho viria).
fn refresh_window_switcher(
    kwin_list: Option<std::io::Result<Vec<toolbox_core::window_switcher::OpenWindow>>>,
    desktop_apps: &mut toolbox_linux::desktop_apps::DesktopAppCache,
    activity: &activity::Activity,
    state: &mut State,
    generation: u64,
    switcher: WindowSwitcher,
    update: impl FnOnce(Option<(toolbox_core::Menu, u64)>) -> bool,
) -> Vec<Effect> {
    if !state.menu_open() || state.menu_generation() != generation {
        return Vec::new();
    }
    let menu = match kwin_list {
        Some(Ok(windows)) => switcher_menu(&windows, desktop_apps, switcher).map(|(m, _)| m),
        Some(Err(e)) => {
            tracing::warn!(
                source = "kwin",
                kind = ?e.kind(),
                "seletor de janelas: lista após fechar indisponível"
            );
            activity.fail("Seletor de janelas: KWin não respondeu".to_owned());
            None
        }
        None => None,
    };
    let renewed = menu.and_then(|menu| {
        let renewed = state.renew_switcher(generation, menu.clone())?;
        Some((menu, renewed))
    });
    let current = renewed.as_ref().map_or(generation, |(_, g)| *g);
    if update(renewed) {
        Vec::new()
    } else {
        state.menu_unavailable(current)
    }
}

/// Menu do seletor no estilo `switcher` e o modo do overlay; `None` sem janelas.
fn switcher_menu(
    windows: &[toolbox_core::window_switcher::OpenWindow],
    desktop_apps: &mut toolbox_linux::desktop_apps::DesktopAppCache,
    switcher: WindowSwitcher,
) -> Option<(toolbox_core::Menu, OpenMode)> {
    use toolbox_core::window_switcher::{build_thumbnail_menu, build_window_menu};

    let resolve = |w: &toolbox_core::window_switcher::OpenWindow| desktop_apps.resolve(w);
    if switcher == WindowSwitcher::RadialThumbnails {
        build_thumbnail_menu(windows, resolve).map(|m| (m, OpenMode::HeldThumbnails))
    } else {
        build_window_menu(windows, resolve).map(|m| (m, OpenMode::HeldPushOut))
    }
}

/// Trata o desfecho do pedido de fechar janela (nunca registra títulos nem o id).
fn report_close_window(
    result: std::io::Result<toolbox_linux::kwin::WindowClose>,
    activity: &activity::Activity,
) {
    use toolbox_linux::kwin::WindowClose;
    match result {
        Ok(WindowClose::Closed) => {
            tracing::info!(source = "kwin", "janela fechada pelo seletor");
        }
        Ok(WindowClose::StillOpen) => {
            // Sem confirmação no prazo: a janela pode estar perguntando "salvar?", ou o KWin
            // não rodou o pedido a tempo. A lista nova diz se ela segue aberta.
            tracing::info!(
                source = "kwin",
                "seletor de janelas: pedido de fechar sem confirmação no prazo"
            );
        }
        Ok(WindowClose::Gone) => {
            tracing::info!(
                source = "kwin",
                "seletor de janelas: a janela já tinha fechado"
            );
        }
        Err(e) => {
            tracing::warn!(
                source = "kwin",
                kind = ?e.kind(),
                "seletor de janelas: falha ao pedir para fechar a janela"
            );
            activity.fail("Seletor de janelas: KWin não respondeu".to_owned());
        }
    }
}

/// Trata o desfecho da ativação de janela na ponte KWin (nunca registra títulos).
fn report_focus_window(result: Option<std::io::Result<bool>>, activity: &activity::Activity) {
    match result {
        Some(Ok(true)) => {
            tracing::debug!(source = "kwin", "janela focada pelo seletor radial");
        }
        Some(Ok(false)) => {
            tracing::info!(
                source = "kwin",
                "seletor de janelas: janela fechada antes da ativação"
            );
            activity.fail("Janela não existe mais".to_owned());
        }
        Some(Err(e)) => {
            tracing::warn!(
                source = "kwin",
                kind = ?e.kind(),
                "seletor de janelas: falha ao ativar janela"
            );
            activity.fail("Seletor de janelas: KWin não respondeu".to_owned());
        }
        None => {
            activity.fail("Seletor de janelas: KWin indisponível".to_owned());
        }
    }
}

/// Ajustes do gesto do controle: o tempo de segurar é `[gamepad] long_press_ms`, que herda o dos
/// botões laterais enquanto não for definido.
fn pad_settings(config: &toolbox_core::Config) -> PadSettings {
    PadSettings {
        trigger: config.gamepad.trigger,
        hold: Duration::from_millis(u64::from(config.pad_long_press_ms())),
        deadzone: config.gamepad.deadzone,
        switcher: config.gamepad.switcher,
    }
}

fn execute(e: &Effect, parts: &Parts) {
    let overlay = parts.overlay.as_ref();
    match e {
        Effect::SetEnabled(on) => {
            tracing::info!(gestos = on, "gestos ligados/desligados");
            if let Some(h) = &parts.input {
                h.set_enabled(*on);
            }
        }
        Effect::SetThreshold(ms) => {
            tracing::info!(ms, "limiar do pressionamento longo");
            if let Some(h) = &parts.input {
                h.set_threshold_ms(*ms);
            }
        }
        Effect::SetLongPress(b, on) => {
            tracing::debug!(botao = ?b, longo = on, "gesto longo por botão");
            if let Some(h) = &parts.input {
                h.set_long_press(*b, *on);
            }
        }
        Effect::SetWheelHold(b, on) => {
            if let Some(h) = &parts.input {
                h.set_wheel_hold(*b, *on);
            }
        }
        // O início espera a devolução do foco pelo overlay, com prazo. A soltura fica no
        // laço do daemon para independer da fila de trabalho.
        Effect::HoldShortcut(combo) => {
            let result = parts.keys.hold(combo);
            if result.is_err()
                && let Some(k) = &parts.kwin
            {
                k.cancel_window_switch();
            }
            shortcut("segurar", result);
        }
        Effect::TapShortcut { reverse } => {
            if let Some(k) = &parts.kwin {
                k.refresh_window_switch();
            }
            shortcut("repetir", parts.keys.tap_held(*reverse));
        }
        Effect::ReleaseShortcut | Effect::FinishWindowSwitch => {
            if let Some(k) = &parts.kwin {
                if matches!(e, Effect::FinishWindowSwitch) {
                    k.finish_window_switch();
                } else {
                    k.cancel_window_switch();
                }
            }
            shortcut("soltar", parts.keys.release_all());
        }
        // Só arma o pedido, sem D-Bus: a injeção não espera o KWin.
        Effect::BeginWindowSwitch => {
            if let Some(k) = &parts.kwin {
                k.begin_window_switch();
            }
        }
        Effect::CancelWindowSwitch => {
            if let Some(k) = &parts.kwin {
                k.cancel_window_switch();
            }
        }
        Effect::RestartNeeded => {
            tracing::warn!("input.device ou handy mudou: reinicie o toolboxd para aplicar");
        }
        Effect::ReleaseHeldMenu => {
            if let Some(o) = overlay {
                o.release_held();
            }
        }
        Effect::PadAim { x, y, source } => {
            if let Some(o) = overlay {
                o.pad_aim(*x, *y, *source);
            }
        }
        Effect::PadRight { x, y } => {
            if let Some(o) = overlay {
                o.pad_right(*x, *y);
            }
        }
        Effect::PadRelease { stay_open } => {
            if let Some(o) = overlay {
                o.pad_release(*stay_open);
            }
        }
        Effect::PadConfirm => {
            if let Some(o) = overlay {
                o.pad_confirm();
            }
        }
        Effect::PadCancel => {
            if let Some(o) = overlay {
                o.pad_cancel();
            }
        }
        Effect::PadShortcut { code } => {
            if let Some(o) = overlay {
                o.pad_shortcut(*code);
            }
        }
        Effect::PadMenuClosed => {
            if let Some(g) = &parts.gamepad {
                g.menu_closed();
            }
        }
        Effect::CloseMenu => {
            if let Some(o) = overlay {
                o.close();
            }
        }
        Effect::StartDictation(m) => parts.worker.send(Job::StartDictation(*m)),
        Effect::StopDictation(m) => parts.worker.send(Job::StopDictation(*m)),
        Effect::CancelDictation => parts.worker.send(Job::CancelDictation),
        Effect::RunAction(Action::PadMouse) => {
            if let Some(g) = &parts.gamepad {
                g.toggle_mouse_mode();
            }
        }
        Effect::RunAction(a) => parts.worker.send(Job::Run(a.clone())),
        Effect::ReplayClick(b) => {
            tracing::debug!(botao = ?b, "clique retido sem ditado: reenviado");
            if let Some(h) = &parts.input {
                h.replay_click(*b);
            }
        }
        Effect::ClearClipHistory => parts.worker.send(Job::ClipClear),
        // Tratados no laço.
        Effect::Quit
        | Effect::ReloadConfig
        | Effect::OpenMenu { .. }
        | Effect::OpenPadMenu { .. }
        | Effect::OpenWindowSwitcher { .. }
        | Effect::FocusWindow { .. }
        | Effect::CloseWindow { .. }
        | Effect::OpenThemeTest { .. }
        | Effect::EndThemeTest
        | Effect::SetSessionPaused(_) => {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mouse_is_captured_only_with_wayland_and_the_menu_overlay() {
        assert_eq!(super::capture_blocker(true, true), None);
        let x11 = super::capture_blocker(false, true).expect("sem Wayland");
        assert!(x11.contains("WAYLAND_DISPLAY"), "{x11}");
        let gnome = super::capture_blocker(true, false).expect("sem layer-shell");
        assert!(gnome.contains("layer-shell"), "{gnome}");
        assert!(super::capture_blocker(false, false).is_some());
    }

    use super::*;

    #[test]
    fn active_window_updates_caches_before_unlocking_focus() {
        let gate = FocusGate::new();
        let own = WindowInfo {
            app_id: "toolboxd".into(),
            pid: Some(std::process::id()),
            ..WindowInfo::default()
        };
        let mut cached = String::new();
        update_app_focus(&gate, &own, |app| {
            assert!(gate.is_held());
            app.clone_into(&mut cached);
        });
        assert_eq!(cached, "toolboxd");
        assert!(gate.is_held());

        let terminal = WindowInfo {
            app_id: "org.kde.konsole".into(),
            pid: Some(std::process::id().wrapping_add(1)),
            ..WindowInfo::default()
        };
        for (window, expected) in [(terminal, "org.kde.konsole"), (WindowInfo::default(), "")] {
            gate.hold();
            update_app_focus(&gate, &window, |app| {
                assert!(gate.is_held(), "os caches ainda vão receber o app");
                app.clone_into(&mut cached);
            });
            assert_eq!(cached, expected);
            assert!(!gate.is_held());
        }
    }

    #[test]
    fn reduced_motion_can_be_respected_or_ignored() {
        let mut config = toolbox_core::Config::default();
        let theme = toolbox_core::ThemeCatalog::new()
            .resolve("toolbox")
            .unwrap();
        assert_eq!(
            super::effective_motion(&config, &theme, Some(0.0)).time_scale,
            0.0
        );
        assert_eq!(
            super::effective_motion(&config, &theme, None),
            config.motion_settings(&theme)
        );
        config.respect_reduced_motion = false;
        assert_eq!(
            super::effective_motion(&config, &theme, Some(0.0)),
            config.motion_settings(&theme)
        );
    }

    #[test]
    fn kde_zero_beats_slow_speed() {
        let mut config = toolbox_core::Config {
            motion_speed: 0.25,
            ..toolbox_core::Config::default()
        };
        let theme = toolbox_core::ThemeCatalog::new()
            .resolve("toolbox")
            .unwrap();
        assert_eq!(config.time_scale(&theme), 4.0);
        let motion = super::effective_motion(&config, &theme, Some(0.0));
        assert_eq!(motion.time_scale, 0.0);
        // O KDE só mexe no tempo: a amplitude e o loop seguem a configuração.
        assert_eq!(motion.amplitude, config.motion_amplitude(&theme));
        assert_eq!(motion.loop_on, config.motion_loop_for(&theme));
        // KDE em 0,5 com velocidade 0,5: tempo 1.
        config.motion_speed = 0.5;
        assert_eq!(
            super::effective_motion(&config, &theme, Some(0.5)).time_scale,
            1.0
        );
    }

    #[test]
    fn theme_test_uses_the_edited_preferences_not_the_saved_ones() {
        use toolbox_core::theme::BackdropMode;
        // Salvo: disco, respeitando o KDE em 0 (sem movimento). Em edição: só pílulas, sem
        // respeitar o KDE.
        let saved = toolbox_core::Config {
            respect_reduced_motion: true,
            ..Default::default()
        };
        let prefs = toolbox_core::Config {
            menu_backdrop: BackdropMode::Pilulas,
            respect_reduced_motion: false,
            motion_speed: 0.5,
            ..Default::default()
        }
        .motion_preferences();
        let toolbox = toolbox_core::ThemeCatalog::new()
            .resolve("toolbox")
            .unwrap();
        let config = theme_test_config(&saved, Some(&prefs));
        let (_, motion, mode) = overlay_themes(&config, &toolbox, &[], Some(0.0)).remove(0);
        assert_eq!(mode, BackdropMode::Pilulas);
        assert_eq!(motion.time_scale, 2.0);
        // Arquivo antigo, sem preferências: vale o salvo.
        let config = theme_test_config(&saved, None);
        let (_, motion, mode) = overlay_themes(&config, &toolbox, &[], Some(0.0)).remove(0);
        assert_eq!((mode, motion.time_scale), (BackdropMode::Disco, 0.0));
    }

    #[test]
    fn themes_go_to_the_overlay_with_the_effective_backdrop_mode() {
        use toolbox_core::theme::BackdropMode;
        let mut config = toolbox_core::Config::default();
        let catalog = toolbox_core::ThemeCatalog::new();
        let toolbox = catalog.resolve("toolbox").unwrap();
        let mut own = catalog.resolve("toolbox").unwrap();
        own.name = "proprio".into();
        own.backdrop.mode = Some(BackdropMode::Anel);
        let others = [own.clone()];
        let modes = |config: &toolbox_core::Config| -> Vec<BackdropMode> {
            overlay_themes(config, &toolbox, &others, None)
                .into_iter()
                .map(|(.., mode)| mode)
                .collect()
        };
        // Sem as chaves: disco, como antes; o tema que diz o seu vence o geral.
        assert_eq!(modes(&config), [BackdropMode::Disco, BackdropMode::Anel]);
        let antes = overlay_themes(&config, &toolbox, &others, None);
        config.menu_backdrop = BackdropMode::Pilulas;
        assert_eq!(modes(&config), [BackdropMode::Pilulas, BackdropMode::Anel]);
        // O tema vai como está, sem o modo gravado nele, e o movimento não muda: só o modo.
        let depois = overlay_themes(&config, &toolbox, &others, None);
        for ((t0, m0, _), (t1, m1, _)) in antes.iter().zip(&depois) {
            assert_eq!((t0, m0), (t1, m1));
        }
        assert_eq!(depois[0].0, toolbox);
        assert_eq!(depois[0].0.backdrop.mode, None);
        assert_eq!(depois[1].0, own);
    }

    #[test]
    fn session_pause_keeps_the_handy_hook_from_pasting() {
        use crate::hook::HookHandler;

        let epoch = Arc::new(AtomicU64::new(0));
        let handler = ClipAwareHook {
            dictation: Arc::new(dictation::Dictation::new(
                toolbox_core::Config::default().dictation,
                dictation::RealProviders,
            )),
            clip: None,
            session_epoch: Arc::clone(&epoch),
        };
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(handler.transcription("antes", deadline), "antes");
        epoch.fetch_add(1, Ordering::AcqRel);
        assert_eq!(handler.transcription("durante", deadline), "");
        epoch.fetch_add(1, Ordering::AcqRel);
        assert_eq!(handler.transcription("depois", deadline), "depois");
    }

    #[test]
    fn original_paste_drops_only_the_final_newline() {
        assert_eq!(original_paste("a\nb\n"), "a\nb");
        assert_eq!(original_paste("a\n\n"), "a\n");
        assert_eq!(original_paste("sem quebra"), "sem quebra");
        assert_eq!(original_paste(""), "");
    }

    #[test]
    fn usage_lists_pin_check_subcommand() {
        assert!(USAGE.contains("pin-check"));
    }

    #[test]
    fn thumbnails_use_the_same_focus_path_and_bring_to_mouse_preference() {
        use toolbox_core::{MenuOutcome, SideButton, window_switcher::OpenWindow};

        let config = toolbox_core::Config::from_toml_str(
            r#"
            [input]
            window_to_mouse_monitor = true
            [buttons.forward]
            type = "action"
            action = { type = "keys", combo = "Alt+Tab" }
            window_switcher = "radial_thumbnails"
        "#,
        )
        .unwrap();
        let (mut state, _) = State::new(config);
        let start = state.handle(DaemonEvent::LongStart(SideButton::Forward));
        let [
            Effect::OpenWindowSwitcher {
                generation,
                switcher,
                ..
            },
        ] = start.as_slice()
        else {
            panic!("gesto de miniaturas");
        };
        let (generation, switcher) = (*generation, *switcher);
        let windows = (0..9)
            .map(|n| OpenWindow {
                id: format!("w{n}"),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: format!("Janela {n}"),
                minimized: false,
                active: n == 0,
            })
            .collect();
        let mut cache = toolbox_linux::desktop_apps::DesktopAppCache::with_dirs(vec![], vec![]);
        assert!(open_window_switcher(
            Some(Ok(windows)),
            &mut cache,
            &activity::Activity::default(),
            &mut state,
            generation,
            switcher,
            |menu, mode, mru_release_target| {
                assert_eq!(mode, OpenMode::HeldThumbnails);
                assert_eq!(mru_release_target, Some(vec![1]));
                assert_eq!(menu.items.len(), 9);
                true
            }
        ));
        assert_eq!(
            state.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Selected(vec![8])
            }),
            vec![Effect::FocusWindow {
                id: "w8".into(),
                bring_to_mouse: true
            }]
        );
    }

    #[test]
    fn closing_a_window_refreshes_the_open_switcher_and_an_empty_list_closes_it() {
        use toolbox_core::{MenuOutcome, SideButton, window_switcher::OpenWindow};

        let config = toolbox_core::Config::from_toml_str(
            r#"
            [buttons.forward]
            type = "action"
            action = { type = "keys", combo = "Alt+Tab" }
            window_switcher = "radial_thumbnails"
        "#,
        )
        .unwrap();
        let (mut state, _) = State::new(config);
        let generation = match state
            .handle(DaemonEvent::LongStart(SideButton::Forward))
            .as_slice()
        {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("{other:?}"),
        };
        let window = |n: usize| OpenWindow {
            id: format!("w{n}"),
            app_id: "app".into(),
            desktop_file: String::new(),
            title: format!("Janela {n}"),
            minimized: false,
            active: n == 0,
        };
        let mut cache = toolbox_linux::desktop_apps::DesktopAppCache::with_dirs(vec![], vec![]);
        let activity = activity::Activity::default();
        assert!(open_window_switcher(
            Some(Ok((0..3).map(window).collect())),
            &mut cache,
            &activity,
            &mut state,
            generation,
            WindowSwitcher::RadialThumbnails,
            |_, _, _| true,
        ));
        let mut refresh = |state: &mut State, list, generation| {
            let mut sent = None;
            let effects = refresh_window_switcher(
                list,
                &mut cache,
                &activity,
                state,
                generation,
                WindowSwitcher::RadialThumbnails,
                |update| {
                    sent = Some(update);
                    true
                },
            );
            assert!(effects.is_empty(), "{effects:?}");
            sent
        };
        // Fechou a w1: o seletor recebe a lista nova, na mesma ordem, numa geração nova, e
        // segue aberto.
        let Some(Some((menu, renewed))) =
            refresh(&mut state, Some(Ok(vec![window(0), window(2)])), generation)
        else {
            panic!("esperava a lista nova")
        };
        assert_ne!(renewed, generation);
        let ids: Vec<_> = menu
            .items
            .iter()
            .map(|item| match &item.action {
                Some(Action::FocusWindow { id }) => id.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(ids, ["w0", "w2"]);
        assert!(state.menu_open());
        // Um pedido da geração antiga (já substituída) não mexe em nada.
        assert_eq!(
            refresh(&mut state, Some(Ok(vec![window(0)])), generation),
            None
        );
        // Lista vazia ou KWin fora: o seletor fecha.
        assert_eq!(refresh(&mut state, Some(Ok(vec![])), renewed), Some(None));
        assert_eq!(refresh(&mut state, None, renewed), Some(None));
        // Uma escolha na fila, feita na lista velha, é descartada: o índice dela é de outra lista.
        assert!(
            state
                .handle(DaemonEvent::Menu {
                    generation,
                    outcome: MenuOutcome::Selected(vec![1]),
                })
                .is_empty()
        );
        // Na lista nova, o segundo cartão é a w2.
        assert_eq!(
            state.handle(DaemonEvent::Menu {
                generation: renewed,
                outcome: MenuOutcome::Selected(vec![1]),
            }),
            vec![Effect::FocusWindow {
                id: "w2".into(),
                bring_to_mouse: false
            }]
        );
        // Com o seletor já fechado, nada é atualizado.
        assert_eq!(
            refresh(&mut state, Some(Ok(vec![window(0)])), renewed),
            None
        );
    }

    /// KWin falso do seletor: registra os pedidos de fechar e devolve a lista seguinte.
    struct FakeWindows {
        closed: std::cell::RefCell<Vec<String>>,
        close: fn() -> std::io::Result<toolbox_linux::kwin::WindowClose>,
        lists: std::cell::RefCell<
            Vec<std::io::Result<Vec<toolbox_core::window_switcher::OpenWindow>>>,
        >,
    }
    impl SwitcherWindows for FakeWindows {
        fn close_window(&self, id: &str) -> std::io::Result<toolbox_linux::kwin::WindowClose> {
            self.closed.borrow_mut().push(id.to_owned());
            (self.close)()
        }
        fn list_windows(&self) -> std::io::Result<Vec<toolbox_core::window_switcher::OpenWindow>> {
            self.lists.borrow_mut().remove(0)
        }
    }

    #[test]
    fn the_close_effect_closes_by_id_then_sends_the_new_list_or_closes_the_switcher() {
        use toolbox_core::{MenuOutcome, SideButton, window_switcher::OpenWindow};
        use toolbox_linux::kwin::WindowClose;

        let config = toolbox_core::Config::from_toml_str(
            r#"
            [buttons.forward]
            type = "action"
            action = { type = "keys", combo = "Alt+Tab" }
            window_switcher = "radial_thumbnails"
        "#,
        )
        .unwrap();
        let window = |n: usize| OpenWindow {
            id: format!("w{n}"),
            app_id: "app".into(),
            desktop_file: String::new(),
            title: format!("Janela {n}"),
            minimized: false,
            active: n == 0,
        };
        let mut cache = toolbox_linux::desktop_apps::DesktopAppCache::with_dirs(vec![], vec![]);
        let activity = activity::Activity::default();
        let (mut state, _) = State::new(config);
        let generation = match state
            .handle(DaemonEvent::LongStart(SideButton::Forward))
            .as_slice()
        {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("{other:?}"),
        };
        assert!(open_window_switcher(
            Some(Ok((0..3).map(window).collect())),
            &mut cache,
            &activity,
            &mut state,
            generation,
            WindowSwitcher::RadialThumbnails,
            |_, _, _| true,
        ));
        // Botão direito no segundo cartão: o efeito leva o id da janela, nunca o título.
        let effects = state.handle(DaemonEvent::Menu {
            generation,
            outcome: MenuOutcome::CloseWindow(vec![1]),
        });
        let [Effect::CloseWindow { id, switcher, .. }] = effects.as_slice() else {
            panic!("esperava CloseWindow: {effects:?}")
        };
        let (id, switcher) = (id.clone(), *switcher);
        let kwin = FakeWindows {
            closed: Default::default(),
            close: || Ok(WindowClose::Closed),
            lists: std::cell::RefCell::new(vec![Ok(vec![window(0), window(2)])]),
        };
        let mut sent = Vec::new();
        let effects = close_from_switcher(
            Some(&kwin),
            &id,
            &mut cache,
            &activity,
            &mut state,
            generation,
            switcher,
            |update| {
                sent.push(update);
                true
            },
        );
        assert!(effects.is_empty(), "{effects:?}");
        assert_eq!(*kwin.closed.borrow(), ["w1"]);
        let [Some((menu, renewed))] = sent.as_slice() else {
            panic!("esperava a lista nova: {sent:?}")
        };
        assert_eq!(menu.items.len(), 2);
        let renewed = *renewed;

        // A janela perguntou "salvar?" (sem confirmação no prazo): a lista segue com ela.
        let kwin = FakeWindows {
            closed: Default::default(),
            close: || Ok(WindowClose::StillOpen),
            lists: std::cell::RefCell::new(vec![Ok(vec![window(0), window(2)])]),
        };
        let mut sent = Vec::new();
        close_from_switcher(
            Some(&kwin),
            "w2",
            &mut cache,
            &activity,
            &mut state,
            renewed,
            switcher,
            |update| {
                sent.push(update);
                true
            },
        );
        let [Some((menu, newer))] = sent.as_slice() else {
            panic!("esperava a lista nova: {sent:?}")
        };
        assert_eq!(menu.items.len(), 2);
        let newer = *newer;

        // A última janela fechou: lista vazia, o seletor fecha.
        let kwin = FakeWindows {
            closed: Default::default(),
            close: || Ok(WindowClose::Closed),
            lists: std::cell::RefCell::new(vec![Ok(vec![])]),
        };
        let mut sent = Vec::new();
        close_from_switcher(
            Some(&kwin),
            "w0",
            &mut cache,
            &activity,
            &mut state,
            newer,
            switcher,
            |update| {
                sent.push(update);
                true
            },
        );
        assert_eq!(sent, [None]);

        // Sem KWin: nada a fechar; o seletor fecha. Overlay morto: o estado fecha sozinho.
        let mut sent = Vec::new();
        let effects = close_from_switcher(
            None::<&FakeWindows>,
            "w0",
            &mut cache,
            &activity,
            &mut state,
            newer,
            switcher,
            |update| {
                sent.push(update);
                false
            },
        );
        assert_eq!(sent, [None]);
        assert!(!state.menu_open(), "{effects:?}");
    }

    // Leva 3b, Task 12: fluxo completo no daemon (KWin fora/vazio -> aviso curto, nada preso;
    // janelas abertas -> menu montado -> soltar na janela foca o id certo; centro cancela).
    #[test]
    fn window_switcher_flow_handles_kwin_failure_empty_and_focus_effect() {
        use toolbox_core::window_switcher::OpenWindow;
        use toolbox_core::{ButtonRole, MenuOutcome, SideButton, WindowSwitcher};

        let mut cfg = toolbox_core::Config::default();
        cfg.buttons.forward = ButtonRole::Action {
            action: Action::Keys {
                combo: "Alt+Tab".into(),
            },
        };
        cfg.buttons.window_switcher.forward = WindowSwitcher::Radial;
        let (mut state, _) = State::new(cfg);
        let mut cache = toolbox_linux::desktop_apps::DesktopAppCache::with_dirs(vec![], vec![]);
        let activity = activity::Activity::default();

        // 1. KWin não responde: aviso curto, nada preso.
        let gen1 = match state
            .handle(DaemonEvent::LongStart(SideButton::Forward))
            .as_slice()
        {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("esperava OpenWindowSwitcher, veio {other:?}"),
        };
        let opened = open_window_switcher(
            Some(Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timeout",
            ))),
            &mut cache,
            &activity,
            &mut state,
            gen1,
            WindowSwitcher::Radial,
            |_, _, _| panic!("overlay não deve abrir sem janelas"),
        );
        assert!(!opened);
        assert!(state.menu_unavailable(gen1).is_empty());
        assert!(!state.menu_open());
        assert!(
            state
                .handle(DaemonEvent::LongEnd(SideButton::Forward))
                .is_empty()
        );

        // 2. KWin retorna 0 janelas: não abre overlay e nada fica preso.
        let gen2 = match state
            .handle(DaemonEvent::LongStart(SideButton::Forward))
            .as_slice()
        {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("esperava OpenWindowSwitcher, veio {other:?}"),
        };
        assert!(!open_window_switcher(
            Some(Ok(Vec::new())),
            &mut cache,
            &activity,
            &mut state,
            gen2,
            WindowSwitcher::Radial,
            |_, _, _| panic!("overlay não deve abrir vazio"),
        ));
        assert!(state.menu_unavailable(gen2).is_empty());

        // 3. KWin retorna 2 janelas do Firefox e 1 do Konsole -> escolher a 2ª do Firefox foca
        // exatamente "{ff-2}".
        let gen3 = match state
            .handle(DaemonEvent::LongStart(SideButton::Forward))
            .as_slice()
        {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("esperava OpenWindowSwitcher, veio {other:?}"),
        };
        let windows = vec![
            OpenWindow {
                id: "{ff-1}".into(),
                app_id: "firefox".into(),
                desktop_file: "firefox".into(),
                title: "Docs".into(),
                minimized: false,
                active: true,
            },
            OpenWindow {
                id: "{ff-2}".into(),
                app_id: "firefox".into(),
                desktop_file: "firefox".into(),
                title: "Email".into(),
                minimized: false,
                active: false,
            },
            OpenWindow {
                id: "{k-1}".into(),
                app_id: "org.kde.konsole".into(),
                desktop_file: "org.kde.konsole".into(),
                title: "bash".into(),
                minimized: false,
                active: false,
            },
        ];
        let mut received_menu = None;
        assert!(open_window_switcher(
            Some(Ok(windows)),
            &mut cache,
            &activity,
            &mut state,
            gen3,
            WindowSwitcher::Radial,
            |m, mode, mru_release_target| {
                assert_eq!(mode, OpenMode::HeldPushOut);
                assert_eq!(mru_release_target, Some(vec![0, 1]));
                received_menu = Some(m);
                true
            },
        ));
        let menu = received_menu.expect("menu entregue ao overlay");
        assert!(menu.validate().is_ok());
        assert_eq!(menu.items[0].label, "Firefox");
        assert!(menu.items[0].is_submenu());
        assert_eq!(menu.items[1].label, "Konsole");

        let focus_eff = state.handle(DaemonEvent::Menu {
            generation: gen3,
            outcome: MenuOutcome::Selected(vec![0, 1]),
        });
        assert_eq!(
            focus_eff,
            vec![Effect::FocusWindow {
                id: "{ff-2}".into(),
                bring_to_mouse: false,
            }]
        );
        report_focus_window(Some(Ok(true)), &activity);
        report_focus_window(Some(Ok(false)), &activity);
        report_focus_window(None, &activity);
    }
}
