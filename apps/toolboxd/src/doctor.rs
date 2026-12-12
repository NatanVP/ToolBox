//! `toolboxd doctor`: diagnóstico só de leitura do ambiente do ToolBox.
//!
//! Cada item sai como `OK`, `AVISO` ou `FALHA`, com uma dica curta de correção. O código de
//! saída é 1 se algum item essencial falhou (config inválida, mouse ou `/dev/uinput`
//! inacessíveis, compositor sem layer-shell, arquivo de segredos inseguro).
//!
//! Nada é alterado: o mouse é aberto só para leitura, sem grab (`EVIOCGBIT`); o `/dev/uinput` é
//! aberto e fechado sem criar dispositivo; o daemon é detectado por um `connect` ao socket de
//! controle, sem enviar nada (o `doctor` nunca pega o `flock` do `toolbox.lock`, para não
//! impedir um daemon que esteja subindo); compositor, `systemctl` e `pacman` têm prazo; os
//! provedores recebem um `GET` leve (sem texto ditado; remoto só com
//! `consent = true`). Nunca imprime segredos nem conteúdo de arquivos do usuário: só caminhos,
//! permissões e válido/inválido.

use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use toolbox_core::Config;
use toolbox_core::dictation::ProviderConfig;
use toolbox_linux::rewrite::secrets::{FileSecrets, SecretError};
use toolbox_linux::rewrite::{ProbeError, probe};

use crate::{hook, ipc, perf, settings};

/// Prazo do `GET` de um provedor local (Ollama na própria máquina).
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(1);
/// Prazo do `GET` de um provedor remoto: TLS e lista de modelos pela internet não cabem em 1 s.
const REMOTE_PROVIDER_TIMEOUT: Duration = Duration::from_secs(8);
/// A regra udev do repositório, para comparar com a instalada.
const UDEV_RULE: &str = include_str!("../../../packaging/linux/70-toolbox.rules");
const UDEV_RULE_NAME: &str = "70-toolbox.rules";
/// Serve a quem baixou o release e a quem compilou: nenhum dos dois vira comando pronto,
/// porque o caminho depende de onde a pasta está.
const INSTALL_HINT: &str =
    "rode ./install-release.sh na pasta do release (compilando do código: scripts/install-user.sh)";
/// A janela usa o nome da regra neste texto para oferecer o botão de instalar.
const UDEV_HINT: &str = "instale a regra udev 70-toolbox.rules (uaccess): botão em Primeiros \
     passos, ./install-release.sh na pasta do release ou, no código, os comandos que \
     scripts/install-user.sh mostra; depois entre de novo na sessão";
const UDEV_DIRS: [&str; 3] = [
    "/etc/udev/rules.d",
    "/usr/lib/udev/rules.d",
    "/lib/udev/rules.d",
];
const UNIT: &str = "toolboxd.service";
/// Janela de medição da linha "desempenho".
const PERF_WINDOW: Duration = Duration::from_secs(10);
/// Relativos a `$XDG_DATA_HOME` (os mesmos que o `scripts/install-user.sh` grava).
const DESKTOP_ENTRIES: [&str; 4] = [
    "applications/toolbox.desktop",
    "applications/toolbox-studio.desktop",
    "applications/toolbox-settings.desktop",
    "krunner/dbusplugins/org.toolbox.krunner.desktop",
];
const LAYER_SHELL: &str = "zwlr_layer_shell_v1";
const DATA_CONTROL: &str = "ext_data_control_manager_v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Level::Ok => "OK",
            Level::Warn => "AVISO",
            Level::Fail => "FALHA",
        }
    }
}

/// Um item do diagnóstico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub level: Level,
    pub item: String,
    pub detail: String,
    pub hint: Option<String>,
    /// Programas do sistema que faltam (só no item "programas do sistema"): a janela monta o
    /// comando de instalação da distribuição com eles.
    pub programs: Vec<String>,
}

fn check(level: Level, item: &str, detail: impl Into<String>, hint: Option<&str>) -> Check {
    Check {
        level,
        item: item.to_owned(),
        detail: detail.into(),
        hint: hint.map(str::to_owned),
        programs: Vec::new(),
    }
}

/// Texto do relatório: uma linha por item, a dica indentada abaixo, e o resumo.
pub fn render(checks: &[Check]) -> String {
    let mut out = String::from("toolboxd doctor (diagnóstico só de leitura)\n\n");
    for c in checks {
        out.push_str(&format!(
            "[{:<5}] {}: {}\n",
            c.level.tag(),
            c.item,
            c.detail
        ));
        if let Some(h) = &c.hint {
            out.push_str(&format!("        dica: {h}\n"));
        }
    }
    let count = |l| checks.iter().filter(|c| c.level == l).count();
    out.push_str(&format!(
        "\n{} OK, {} AVISO, {} FALHA\n",
        count(Level::Ok),
        count(Level::Warn),
        count(Level::Fail)
    ));
    out
}

/// `toolboxd doctor --json`.
pub fn to_json(checks: &[Check]) -> String {
    let items: Vec<serde_json::Value> = checks
        .iter()
        .map(|c| {
            let state = match c.level {
                Level::Ok => "ok",
                Level::Warn => "atenção",
                Level::Fail => "falta",
            };
            let detail = match &c.hint {
                Some(h) => format!("{} — {h}", c.detail),
                None => c.detail.clone(),
            };
            let mut item = serde_json::json!({
                "id": slug(&c.item),
                "título": c.item,
                "estado": state,
                "detalhe": detail,
            });
            if let Some(command) = c.hint.as_deref().and_then(command_in) {
                item["comando"] = command.into();
            }
            if !c.programs.is_empty() {
                item["programas"] = c.programs.clone().into();
            }
            item
        })
        .collect();
    serde_json::Value::Array(items).to_string()
}

/// Id estável de um item: o nome sem acento, só letras, dígitos e `-`.
fn slug(item: &str) -> String {
    toolbox_core::studio::fold(item)
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// O comando pronto para colar que a dica pede, se houver um. As dicas são texto corrido; só
/// estes comandos conhecidos viram botão.
fn command_in(hint: &str) -> Option<String> {
    if let Some(path) = hint.strip_prefix("chmod 600 ") {
        // Aspas simples: o caminho pode ter espaços ou caracteres do shell.
        return Some(format!("chmod 600 '{}'", path.replace('\'', "'\\''")));
    }
    [
        "toolboxd init-config",
        "toolboxd chatgpt login",
        "systemctl --user start toolboxd",
        "systemctl --user enable --now toolboxd",
        "systemctl --user enable toolboxd",
    ]
    .into_iter()
    .find(|command| hint.contains(command))
    .map(str::to_owned)
}

/// Sai com falha se algum item essencial falhou.
pub fn exit_code(checks: &[Check]) -> ExitCode {
    if checks.iter().any(|c| c.level == Level::Fail) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub fn run(json: bool) -> ExitCode {
    let mut checks = collect();
    // Só no texto: a medida leva 10 s e o `--json` abre a página "Primeiros passos".
    if !json {
        checks.push(performance(measure_service().as_ref()));
    }
    if json {
        println!("{}", to_json(&checks));
    } else {
        print!("{}", render(&checks));
    }
    exit_code(&checks)
}

fn collect() -> Vec<Check> {
    let mut out = vec![binary()];
    out.push(studio(
        std::env::current_exe().ok().as_deref(),
        std::env::var_os("PATH").as_deref(),
    ));
    out.push(system_programs(std::env::var_os("PATH").as_deref()));
    out.push(desktop_entries(hook::data_home().as_deref()));
    let (cfg_check, config) = config();
    out.push(cfg_check);
    let config = config.unwrap_or_default();
    out.extend(
        config
            .dictation
            .warnings()
            .into_iter()
            .map(|w| check(Level::Warn, "configuração", w, None)),
    );
    out.push(mouse(&config));
    out.push(uinput());
    out.push(udev_rule(installed_udev_rule().as_ref()));
    out.push(daemon());
    out.push(systemd(&systemctl("is-enabled"), &systemctl("is-active")));
    out.push(kwin(toolbox_linux::probe::dbus_name_has_owner(
        "org.kde.KWin",
    )));
    out.extend(wayland(
        toolbox_linux::probe::wayland_globals().map(|g| g.into_iter().map(|g| g.interface)),
    ));
    out.extend(handy(&config));
    out.extend(providers(&config));
    out.push(secrets_file(FileSecrets::default_path()));
    out.push(chatgpt_login(&config));
    out
}

// =========================================================================== desempenho

/// PID do daemon em execução, visto em `proc` (`/proc`): processo `toolboxd` do mesmo usuário e
/// sem argumentos (não é o `doctor` nem o daemon de teste). Filho de outro candidato não conta (o
/// serviço mantém um `fork` de vigia); entre os que sobram, prefere o da unidade do systemd.
fn service_pid(proc: &Path) -> Option<u32> {
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    let found: Vec<(bool, u32, Option<u32>)> = std::fs::read_dir(proc)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let dir = entry.path();
            // O dono primeiro: de processo alheio nada é lido.
            if entry.metadata().ok()?.uid() != uid {
                return None;
            }
            let comm = std::fs::read_to_string(dir.join("comm")).ok()?;
            if comm.trim_end() != "toolboxd" {
                return None;
            }
            // Só `argv[0]`, não vazio, com o seu `\0` no fim.
            let cmdline = std::fs::read(dir.join("cmdline")).ok()?;
            let argv0 = cmdline.strip_suffix(&[0]).unwrap_or_default();
            if argv0.is_empty() || argv0.contains(&0) {
                return None;
            }
            let unit = std::fs::read_to_string(dir.join("cgroup")).is_ok_and(|c| c.contains(UNIT));
            let parent = std::fs::read_to_string(dir.join("status"))
                .ok()
                .and_then(|s| {
                    s.lines()
                        .find_map(|l| l.strip_prefix("PPid:")?.trim().parse().ok())
                });
            Some((unit, pid, parent))
        })
        .collect();
    found
        .iter()
        .filter(|(_, _, parent)| !found.iter().any(|&(_, pid, _)| *parent == Some(pid)))
        .map(|&(unit, pid, _)| (unit, pid))
        .max()
        .map(|(_, pid)| pid)
}

fn measure_service() -> Option<perf::Usage> {
    let dir = Path::new("/proc").join(service_pid(Path::new("/proc"))?.to_string());
    let before = perf::read(&dir).ok()?;
    eprintln!(
        "medindo o serviço por {} s (deixe o mouse parado)…",
        PERF_WINDOW.as_secs()
    );
    let start = std::time::Instant::now();
    std::thread::sleep(PERF_WINDOW);
    let after = perf::read(&dir).ok()?;
    Some(perf::usage(&before, &after, start.elapsed()))
}

/// Linha "desempenho": `None` = nenhum serviço para medir.
pub fn performance(usage: Option<&perf::Usage>) -> Check {
    let item = "desempenho";
    let Some(usage) = usage else {
        return check(
            Level::Warn,
            item,
            "serviço parado ou ilegível; nada medido",
            Some("systemctl --user start toolboxd"),
        );
    };
    let over = usage.over(perf::BUDGET);
    if over.is_empty() {
        check(Level::Ok, item, usage.summary(), None)
    } else {
        let detail = format!(
            "acima do limite: {}. Medido: {}",
            over.join("; "),
            usage.summary()
        );
        let hint = "compare com docs/research/18-desempenho.md; meça com o ToolBox ocioso";
        check(Level::Warn, item, detail, Some(hint))
    }
}

// =========================================================================== itens do sistema

fn binary() -> Check {
    let version = env!("CARGO_PKG_VERSION");
    match std::env::current_exe() {
        Ok(p) => check(
            Level::Ok,
            "binário",
            format!("{} (versão {version})", p.display()),
            None,
        ),
        Err(e) => check(
            Level::Warn,
            "binário",
            format!("caminho desconhecido ({:?}); versão {version}", e.kind()),
            None,
        ),
    }
}

/// O `toolbox-studio` (janela do Estúdio) ao lado do daemon ou no `PATH`, como o daemon o
/// procura: sem ele, a pílula do Estúdio só avisa.
pub fn studio(daemon: Option<&Path>, path: Option<&std::ffi::OsStr>) -> Check {
    let item = "Estúdio";
    let sibling = crate::text_tools::studio_program(daemon);
    let found = if sibling.is_absolute() {
        Some(sibling)
    } else {
        executable_in(path, "toolbox-studio")
    };
    match found {
        Some(f) => check(Level::Ok, item, format!("{} instalado", f.display()), None),
        None => check(
            Level::Warn,
            item,
            "toolbox-studio não está ao lado do toolboxd nem no PATH",
            Some(INSTALL_HINT),
        ),
    }
}

/// Um executável `name` numa das pastas do `PATH`.
fn executable_in(path: Option<&std::ffi::OsStr>, name: &str) -> Option<PathBuf> {
    path.and_then(|p| {
        std::env::split_paths(p)
            .map(|dir| dir.join(name))
            .find(|f| crate::text_tools::is_executable(f))
    })
}

/// Programas de captura e OCR. As pendências instaláveis vão em `programs`, para a janela
/// montar o comando da distribuição. Só as ações que dependem deles deixam de funcionar.
pub fn system_programs(path: Option<&std::ffi::OsStr>) -> Check {
    use toolbox_linux::ocr::{LocalStatus, local_status};

    let item = "programas do sistema";
    let mut details = Vec::new();
    let mut missing = Vec::new();
    match local_status(path) {
        LocalStatus::Missing => {
            details.push("falta tesseract (OCR)");
            missing.push("tesseract");
        }
        LocalStatus::MissingLanguages => {
            details.push("OCR sem dados de português ou inglês no Tesseract");
            missing.push("tesseract-languages");
        }
        LocalStatus::Unavailable => details.push("não consegui consultar os idiomas do Tesseract"),
        LocalStatus::Ready => {}
    }
    if executable_in(path, "spectacle").is_none() {
        details.push("falta spectacle (captura de tela)");
        missing.push("spectacle");
    }
    if details.is_empty() {
        return check(Level::Ok, item, "tesseract, spectacle", None);
    }
    let hint =
        (!missing.is_empty()).then_some("instale pelo gerenciador de pacotes da sua distribuição");
    let mut c = check(Level::Warn, item, details.join(". "), hint);
    c.programs = missing.into_iter().map(str::to_owned).collect();
    c
}

/// Entradas do menu de apps e plugin do KRunner, gravados pelo instalador.
pub fn desktop_entries(data_home: Option<&Path>) -> Check {
    let item = "menu do KDE e KRunner";
    let hint = Some(INSTALL_HINT);
    let Some(data) = data_home else {
        return check(
            Level::Warn,
            item,
            "sem XDG_DATA_HOME nem HOME absolutos",
            hint,
        );
    };
    let missing: Vec<&str> = DESKTOP_ENTRIES
        .into_iter()
        .filter(|e| !data.join(e).is_file())
        .collect();
    if missing.is_empty() {
        check(Level::Ok, item, "entradas instaladas", None)
    } else {
        let detail = format!("faltam em {}: {}", data.display(), missing.join(", "));
        check(Level::Warn, item, detail, hint)
    }
}

fn config() -> (Check, Option<Config>) {
    let item = "configuração";
    let Some(path) = settings::config_path() else {
        return (
            check(
                Level::Fail,
                item,
                "sem XDG_CONFIG_HOME nem HOME absolutos",
                None,
            ),
            None,
        );
    };
    let exists = path.exists();
    match settings::load(&path) {
        Ok(c) if exists => (
            check(Level::Ok, item, format!("{} válida", path.display()), None),
            Some(c),
        ),
        Ok(c) => (
            check(
                Level::Warn,
                item,
                format!("{} não existe; valem os padrões", path.display()),
                Some("toolboxd init-config"),
            ),
            Some(c),
        ),
        // Só a linha-resumo (linha/coluna ou chave), nunca o trecho do arquivo.
        Err(e) => (
            check(
                Level::Fail,
                item,
                format!("{} inválida: {}", path.display(), e.summary()),
                Some("corrija o arquivo; o daemon não inicia com ela"),
            ),
            None,
        ),
    }
}

fn mouse(config: &Config) -> Check {
    let item = "mouse (leitura, sem grab)";
    match toolbox_linux::input::probe_mouse(&config.input) {
        Ok(m) if m.side || m.extra => check(
            Level::Ok,
            item,
            format!(
                "{} \"{}\" (voltar: {}, avançar: {})",
                m.node.display(),
                m.name,
                yes(m.side),
                yes(m.extra)
            ),
            None,
        ),
        Ok(m) => check(
            Level::Fail,
            item,
            format!("{} sem BTN_SIDE/BTN_EXTRA", m.node.display()),
            Some("use um mouse com botões laterais ou ajuste input.device"),
        ),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => check(
            Level::Fail,
            item,
            format!("sem permissão: {e}"),
            Some(UDEV_HINT),
        ),
        Err(e) => check(
            Level::Fail,
            item,
            e.to_string(),
            Some("conecte o mouse ou confira input.device"),
        ),
    }
}

fn yes(b: bool) -> &'static str {
    if b { "sim" } else { "não" }
}

fn uinput() -> Check {
    match toolbox_linux::input::uinput_writable() {
        Ok(()) => check(Level::Ok, "/dev/uinput", "gravável", None),
        Err(e) => check(Level::Fail, "/dev/uinput", e.to_string(), Some(UDEV_HINT)),
    }
}

/// Primeira regra `70-toolbox.rules` encontrada nas pastas do udev: (caminho, conteúdo).
fn installed_udev_rule() -> Option<(PathBuf, Option<String>)> {
    UDEV_DIRS.iter().find_map(|d| {
        let p = Path::new(d).join(UDEV_RULE_NAME);
        p.exists().then(|| {
            let text = std::fs::read_to_string(&p).ok();
            (p, text)
        })
    })
}

pub fn udev_rule(installed: Option<&(PathBuf, Option<String>)>) -> Check {
    let item = "regra udev";
    match installed {
        None => check(
            Level::Warn,
            item,
            format!(
                "{UDEV_RULE_NAME} não encontrada em {}",
                UDEV_DIRS.join(", ")
            ),
            Some(UDEV_HINT),
        ),
        Some((p, Some(text))) if text.trim() == UDEV_RULE.trim() => {
            check(Level::Ok, item, format!("{} instalada", p.display()), None)
        }
        Some((p, Some(_))) => check(
            Level::Warn,
            item,
            format!("{} difere da do repositório", p.display()),
            Some(
                "substitua pela regra deste pacote: botão em Primeiros passos ou \
                 ./install-release.sh na pasta do release (no código: scripts/install-user.sh \
                 mostra os comandos)",
            ),
        ),
        Some((p, None)) => check(
            Level::Warn,
            item,
            format!("{} existe, mas não pôde ser lida", p.display()),
            None,
        ),
    }
}

fn daemon() -> Check {
    let item = "daemon";
    let sock = match ipc::socket_path() {
        Ok(p) => p,
        Err(e) => return check(Level::Warn, item, e.to_string(), None),
    };
    daemon_state(&sock)
}

/// Um `connect` aceito no socket de controle significa daemon vivo; a conexão é fechada sem
/// enviar nada (o daemon responde a uma linha vazia e segue). O `flock` do `toolbox.lock` não é
/// tocado: mesmo um lock compartilhado de instantes faria um daemon subindo desistir.
pub fn daemon_state(sock: &Path) -> Check {
    let item = "daemon";
    match UnixStream::connect(sock) {
        Ok(stream) => {
            drop(stream);
            check(
                Level::Ok,
                item,
                format!("rodando ({})", sock.display()),
                None,
            )
        }
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            check(Level::Warn, item, format!("{}: {e}", sock.display()), None)
        }
        // Sem socket, ou socket velho de um daemon que morreu (conexão recusada).
        Err(_) => check(
            Level::Warn,
            item,
            "não está rodando",
            Some("systemctl --user start toolboxd (ou rode `toolboxd`)"),
        ),
    }
}

/// `systemctl --user <verbo> toolboxd.service`, só a primeira palavra da saída, com prazo.
/// O código de saída não importa (`is-active` sai com 3 para `inactive`).
fn systemctl(verb: &str) -> String {
    run_within(Command::new("systemctl").args(["--user", verb, UNIT]))
        .and_then(|o| first_word(&o.stdout))
        .unwrap_or_else(|| "desconhecido".into())
}

/// Um comando externo em até [`probe::COMMAND_TIMEOUT`](toolbox_linux::probe::COMMAND_TIMEOUT);
/// `None` se não rodou ou passou do prazo.
fn run_within(command: &mut Command) -> Option<std::process::Output> {
    use toolbox_linux::probe;
    probe::command_output(command, probe::COMMAND_TIMEOUT).ok()
}

fn first_word(out: &[u8]) -> Option<String> {
    std::str::from_utf8(out)
        .ok()?
        .split_whitespace()
        .next()
        .map(str::to_owned)
}

pub fn systemd(enabled: &str, active: &str) -> Check {
    let item = "unidade systemd";
    let detail = format!("{UNIT}: {enabled}, {active}");
    match (enabled, active) {
        ("enabled" | "enabled-runtime" | "linked", "active") => {
            check(Level::Ok, item, detail, None)
        }
        ("not-found" | "desconhecido", _) => check(
            Level::Warn,
            item,
            format!("{UNIT} não instalada"),
            Some(INSTALL_HINT),
        ),
        (_, "active") => check(
            Level::Warn,
            item,
            detail,
            Some("systemctl --user enable toolboxd (inicia no login)"),
        ),
        _ => check(
            Level::Warn,
            item,
            detail,
            Some("systemctl --user enable --now toolboxd"),
        ),
    }
}

pub fn kwin(owner: Option<bool>) -> Check {
    let item = "KWin (org.kde.KWin)";
    match owner {
        Some(true) => check(Level::Ok, item, "acessível no D-Bus da sessão", None),
        Some(false) => check(
            Level::Warn,
            item,
            "ausente: sem perfis por app nem bloqueio em tela cheia",
            Some("rode dentro de uma sessão Plasma"),
        ),
        None => check(
            Level::Warn,
            item,
            "D-Bus da sessão indisponível",
            Some("confira DBUS_SESSION_BUS_ADDRESS"),
        ),
    }
}

pub fn wayland(globals: io::Result<impl Iterator<Item = String>>) -> Vec<Check> {
    let names: Vec<String> = match globals {
        Ok(g) => g.collect(),
        Err(e) => {
            return vec![check(
                Level::Fail,
                "compositor Wayland",
                format!("sem conexão ({e}): sem menu radial, e o daemon não captura o mouse"),
                Some("o ToolBox precisa de uma sessão KDE Plasma em Wayland (WAYLAND_DISPLAY)"),
            )];
        }
    };
    let has = |i: &str| names.iter().any(|n| n == i);
    vec![
        if has(LAYER_SHELL) {
            check(Level::Ok, "layer-shell", LAYER_SHELL, None)
        } else {
            check(
                Level::Fail,
                "layer-shell",
                format!(
                    "{LAYER_SHELL} não anunciado: sem menu radial, e o daemon não captura o mouse"
                ),
                Some("use o KDE Plasma 6 (KWin) em Wayland; GNOME não oferece o layer-shell"),
            )
        },
        if has(DATA_CONTROL) {
            check(Level::Ok, "clipboard (data-control)", DATA_CONTROL, None)
        } else {
            check(
                Level::Warn,
                "clipboard (data-control)",
                format!("{DATA_CONTROL} não anunciado: sem histórico de clipboard"),
                Some("Plasma 6.3+ anuncia o protocolo"),
            )
        },
    ]
}

// ========================================================================== ditado e Handy

/// Versão pelo pacman, só informativa e só onde ele existe; sem executar o Handy: o `--version`
/// dele poderia abrir a janela ou falar com a instância em execução. Em outras distros a linha
/// sai sem versão, sem aviso.
fn handy_version(bin: &Path) -> Option<String> {
    let pacman = toolbox_linux::handy::resolve_binary("pacman")?;
    let ok = |o: std::process::Output| o.status.success().then_some(o.stdout);
    let out = run_within(Command::new(&pacman).arg("-Qqo").arg(bin)).and_then(ok)?;
    let pkg = String::from_utf8(out).ok()?.trim().to_owned();
    let out = run_within(Command::new(&pacman).args(["-Q", &pkg])).and_then(ok)?;
    Some(String::from_utf8(out).ok()?.trim().to_owned())
}

/// A linha "Handy": achado (pela mesma busca do daemon) ou não, com a versão se houver.
fn handy_found(configured: &str, bin: Option<&Path>, version: Option<String>) -> Check {
    let Some(bin) = bin else {
        return check(
            Level::Warn,
            "Handy",
            format!("`{configured}` não encontrado: sem ditado"),
            Some(
                "instale o Handy 0.10.2+ (https://github.com/cjpais/Handy) com `handy` no PATH \
                 ou indique o caminho completo em handy.binary",
            ),
        );
    };
    let detail = match version {
        Some(version) => format!("{} ({version})", bin.display()),
        None => bin.display().to_string(),
    };
    check(Level::Ok, "Handy", detail, None)
}

fn handy(config: &Config) -> Vec<Check> {
    let configured = config.handy.binary.as_str();
    let Some(bin) = toolbox_linux::handy::resolve_binary(configured) else {
        return vec![handy_found(configured, None, None)];
    };
    let version = handy_version(&bin);
    let mut out = vec![handy_found(configured, Some(&bin), version)];
    out.push(
        match toolbox_linux::probe::dbus_name_has_owner(toolbox_linux::handy::INSTANCE_NAME) {
            Some(true) => check(Level::Ok, "Handy rodando", "instância única no D-Bus", None),
            Some(false) => check(
                Level::Warn,
                "Handy rodando",
                "não está rodando",
                Some("o ToolBox o inicia no primeiro ditado (pode demorar alguns segundos)"),
            ),
            None => check(
                Level::Warn,
                "Handy rodando",
                "D-Bus da sessão indisponível",
                None,
            ),
        },
    );
    out.push(handy_hook());
    out
}

fn handy_hook() -> Check {
    let item = "hook do Handy";
    let (Some(data), Ok(exe)) = (hook::data_home(), std::env::current_exe()) else {
        return check(Level::Warn, item, "sem XDG_DATA_HOME/HOME ou binário", None);
    };
    let path = hook::hook_path(&data);
    match hook::state(&path, &exe) {
        Ok(s) => hook_check(&path, &exe, s),
        Err(e) => check(Level::Warn, item, format!("{}: {e}", path.display()), None),
    }
}

pub fn hook_check(path: &Path, exe: &Path, state: hook::HookState) -> Check {
    let item = "hook do Handy";
    match state {
        hook::HookState::Ours {
            target,
            current: true,
        } => check(
            Level::Ok,
            item,
            format!("{} → {}", path.display(), target.display()),
            None,
        ),
        hook::HookState::Ours { target, .. } => check(
            Level::Warn,
            item,
            format!(
                "aponta para outro binário: {} (este é {})",
                target.display(),
                exe.display()
            ),
            Some("toolboxd handy-hook uninstall && toolboxd handy-hook install"),
        ),
        hook::HookState::Absent => check(
            Level::Warn,
            item,
            format!("não instalado ({}): modos sem reescrita", path.display()),
            Some("toolboxd handy-hook install"),
        ),
        hook::HookState::Foreign => check(
            Level::Warn,
            item,
            format!("{} é um hook do usuário, não do ToolBox", path.display()),
            Some("o ToolBox não o substitui; mova-o se quiser os modos de ditado"),
        ),
    }
}

fn providers(config: &Config) -> Vec<Check> {
    let source = FileSecrets::new(FileSecrets::default_path().unwrap_or_default());
    provider_checks(config, |name, p| {
        let timeout = if p.kind == toolbox_core::dictation::ProviderKind::Ollama {
            PROVIDER_TIMEOUT
        } else {
            REMOTE_PROVIDER_TIMEOUT
        };
        probe(name, p, &source, timeout)
    })
}

/// Provedores escolhidos por algum modo (o padrão entra pelos modos que não escolhem outro).
pub fn used_providers(config: &Config) -> std::collections::BTreeSet<String> {
    let d = &config.dictation;
    d.mode_labels()
        .into_iter()
        .filter_map(|(id, _)| toolbox_core::DictationMode::parse(&id).ok())
        .filter_map(|m| d.mode(m)?.provider)
        .collect()
}

/// Testa só os provedores usados por algum modo: um declarado e sem uso (um Ollama de
/// exemplo, por exemplo) não é contatado nem gera aviso.
pub fn provider_checks(
    config: &Config,
    mut probe: impl FnMut(&str, &ProviderConfig) -> Result<(), ProbeError>,
) -> Vec<Check> {
    let d = &config.dictation;
    let used = used_providers(config);
    let mut out: Vec<Check> = used
        .iter()
        .map(|name| match d.provider(name) {
            Some(p) => provider_check(name, &p, probe(name, &p)),
            None => check(
                Level::Warn,
                &format!("provedor {name}"),
                "usado por um modo, mas não declarado",
                Some("declare [dictation.providers.<nome>]"),
            ),
        })
        .collect();
    out.extend(
        d.providers
            .keys()
            .filter(|name| !used.contains(*name))
            .map(|name| {
                check(
                    Level::Ok,
                    &format!("provedor {name}"),
                    "declarado, sem modo que o use: não testado",
                    None,
                )
            }),
    );
    out
}

/// Nome, tipo e local/remoto: nunca a URL inteira (pode ter credenciais) nem a chave.
pub fn provider_check(name: &str, p: &ProviderConfig, result: Result<(), ProbeError>) -> Check {
    let item = format!("provedor {name}");
    let kind = format!(
        "{:?}, {}",
        p.kind,
        if p.is_local() { "local" } else { "remoto" }
    )
    .to_lowercase();
    // Assinatura ChatGPT: a credencial vem do login, não de secrets.toml.
    let chatgpt = p.kind == toolbox_core::dictation::ProviderKind::Chatgpt;
    let (level, detail, hint) = match result {
        Ok(()) => (Level::Ok, format!("{kind}: alcançável"), None),
        Err(ProbeError::NoConsent) if chatgpt => (
            Level::Warn,
            if p.consent == Some(false) {
                format!("{kind}: não testado (consent = false no config)")
            } else {
                format!("{kind}: não testado (sem aceite do envio à OpenAI)")
            },
            Some(
                "rode `toolboxd chatgpt login` de novo e confirme o envio, ou declare \
                 consent = true em [dictation.providers.chatgpt]; sem isso o texto volta sem \
                 reescrita",
            ),
        ),
        Err(ProbeError::NoConsent) => (
            Level::Warn,
            format!("{kind}: não testado (consent = false)"),
            Some("o texto ditado só sai do computador com consent = true"),
        ),
        Err(ProbeError::Build(e)) => (
            Level::Warn,
            format!("{kind}: {e}"),
            Some(if chatgpt {
                "toolboxd chatgpt login"
            } else {
                "grave a chave em secrets.toml (0600)"
            }),
        ),
        Err(ProbeError::Login(why)) => (
            Level::Warn,
            format!("{kind}: {why}"),
            Some("rode `toolboxd chatgpt login`; sem ele o texto volta sem reescrita"),
        ),
        Err(ProbeError::Skipped(why)) => (Level::Ok, format!("{kind}: {why}"), None),
        Err(ProbeError::Provider(toolbox_core::rewrite::ProviderError::SecretStore)) => (
            Level::Warn,
            format!("{kind}: {}", crate::dictation::WALLET_HINT),
            Some("o login pode existir; sem a carteira o texto volta sem reescrita"),
        ),
        Err(ProbeError::Provider(e)) => (
            Level::Warn,
            format!("{kind}: {e}"),
            Some(if chatgpt {
                "confira a rede e o login (toolboxd chatgpt login); sem ele o texto volta sem \
                 reescrita"
            } else if p.is_local() {
                "inicie o servidor local (ex.: ollama serve); sem ele o texto volta sem reescrita"
            } else {
                "confira a URL, a chave e a rede; sem ele o texto volta sem reescrita"
            }),
        ),
    };
    check(level, &item, detail, hint)
}

/// Algum modo usa um provedor `kind = "chatgpt"`? Um declarado e sem modo não conta, como em
/// [`provider_checks`].
pub fn chatgpt_used(config: &Config) -> bool {
    use toolbox_core::dictation::ProviderKind;
    used_providers(config)
        .iter()
        .filter_map(|name| config.dictation.provider(name))
        .any(|p| p.kind == ProviderKind::Chatgpt)
}

/// Login ChatGPT (SIWC). Sem modo num provedor `kind = "chatgpt"`, nem abre o Secret Service;
/// com ele, só lê o estado local (sem rede e sem diálogo de desbloqueio). Nunca mostra token.
fn chatgpt_login(config: &Config) -> Check {
    use toolbox_linux::rewrite::chatgpt::{self, store::SecretServiceStore};
    if !chatgpt_used(config) {
        return chatgpt_check(None);
    }
    chatgpt_check(Some(chatgpt::status(&SecretServiceStore::background())))
}

/// Linha do login ChatGPT a partir do estado lido (`None` = nenhum provedor o usa).
pub fn chatgpt_check(
    status: Option<
        Result<
            toolbox_linux::rewrite::chatgpt::LoginStatus,
            toolbox_linux::rewrite::secrets::SecretError,
        >,
    >,
) -> Check {
    use toolbox_linux::rewrite::chatgpt::LoginStatus;
    let item = "login ChatGPT";
    let login = Some("rode `toolboxd chatgpt login`");
    match status {
        None => check(
            Level::Ok,
            item,
            "não usado (nenhum modo num provedor kind = \"chatgpt\")",
            None,
        ),
        Some(Err(e)) if e.is_wallet_unavailable() => check(
            Level::Warn,
            item,
            crate::dictation::WALLET_HINT,
            Some("o login pode existir; sem a carteira o texto volta sem reescrita"),
        ),
        Some(Err(e)) => check(
            Level::Warn,
            item,
            format!("credenciais inacessíveis: {e}"),
            Some("destranque a carteira (KWallet) ou rode `toolboxd chatgpt status`"),
        ),
        Some(Ok(LoginStatus::NotRegistered)) => check(Level::Warn, item, "sem login", login),
        Some(Ok(LoginStatus::SignedOut { .. })) => check(
            Level::Warn,
            item,
            "desconectado (logout ou sessão revogada)",
            login,
        ),
        Some(Ok(LoginStatus::SignedIn {
            plan_enabled: false,
            ..
        })) => check(
            Level::Warn,
            item,
            "conectado, sem permissão de uso do plano",
            Some("autorize o uso do plano e rode `toolboxd chatgpt login` de novo"),
        ),
        Some(Ok(LoginStatus::SignedIn {
            expires_in,
            can_refresh,
            ..
        })) => {
            let token = if expires_in > 0 {
                format!("token válido por {} min", expires_in / 60)
            } else if can_refresh {
                "token expirado, renovado no próximo uso".into()
            } else {
                "token expirado sem renovação".into()
            };
            let level = if expires_in > 0 || can_refresh {
                Level::Ok
            } else {
                Level::Warn
            };
            let hint = (level != Level::Ok).then_some("rode `toolboxd chatgpt login`");
            check(level, item, format!("conectado; {token}"), hint)
        }
    }
}

pub fn secrets_file(path: Option<PathBuf>) -> Check {
    let item = "arquivo de segredos";
    let Some(path) = path else {
        return check(Level::Warn, item, "sem XDG_CONFIG_HOME nem HOME", None);
    };
    match FileSecrets::new(path.clone()).check() {
        Ok(None) => check(
            Level::Ok,
            item,
            format!("{} não existe (nenhuma chave em arquivo)", path.display()),
            None,
        ),
        Ok(Some(mode)) => check(
            Level::Ok,
            item,
            format!("{} com permissão {mode:o}", path.display()),
            None,
        ),
        Err(SecretError::InsecurePermissions(_)) => {
            let mode = std::fs::symlink_metadata(&path)
                .map(|m| format!("{:o}", m.permissions().mode() & 0o7777))
                .unwrap_or_else(|_| "?".into());
            let owner = std::fs::symlink_metadata(&path).map(|m| m.uid()).ok();
            check(
                Level::Fail,
                item,
                format!(
                    "{} inseguro (permissão {mode}, dono {}): precisa ser arquivo comum 0600 do usuário",
                    path.display(),
                    owner.map_or("?".into(), |u| u.to_string())
                ),
                Some(&format!("chmod 600 {}", path.display())),
            )
        }
        Err(e) => check(Level::Warn, item, format!("{}: {e}", path.display()), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::rewrite::ProviderError;

    #[test]
    fn performance_line_ok_warns_and_without_service() {
        let proc = std::env::temp_dir().join(format!("toolbox-doctor-proc-{}", std::process::id()));
        let process = |pid: u32, comm: &str, cmdline: &[u8], cgroup: &str| {
            let dir = proc.join(pid.to_string());
            std::fs::create_dir_all(&dir).expect("fixture");
            std::fs::write(dir.join("comm"), format!("{comm}\n")).expect("fixture");
            std::fs::write(dir.join("cmdline"), cmdline).expect("fixture");
            std::fs::write(dir.join("cgroup"), cgroup).expect("fixture");
        };
        process(10, "toolboxd", b"toolboxd\0doctor\0", "x");
        process(11, "toolboxd", b"/b/toolboxd\0--no-devices\0", "x");
        process(12, "outro", b"outro\0", "x");
        // Linha de comando vazia, só o `\0` ou sem o `\0` no fim não é o daemon.
        process(16, "toolboxd", b"", "x");
        process(17, "toolboxd", b"\0", "x");
        process(18, "toolboxd", b"toolboxd\0doctor", "x");
        assert_eq!(service_pid(&proc), None);
        process(13, "toolboxd", b"/b/toolboxd\0", "0::/app.slice/x.scope\n");
        assert_eq!(service_pid(&proc), Some(13));
        process(
            14,
            "toolboxd",
            b"/b/toolboxd\0",
            "0::/app.slice/toolboxd.service\n",
        );
        assert_eq!(service_pid(&proc), Some(14));
        // O serviço mantém um filho (fork) com o mesmo nome e argumentos: vale o pai.
        process(
            15,
            "toolboxd",
            b"/b/toolboxd\0",
            "0::/app.slice/toolboxd.service\n",
        );
        std::fs::write(proc.join("15/status"), "PPid:\t14\n").expect("fixture");
        assert_eq!(service_pid(&proc), Some(14));
        std::fs::remove_dir_all(&proc).expect("limpeza");

        let mut usage = perf::usage(
            &perf::Sample::default(),
            &perf::Sample::default(),
            PERF_WINDOW,
        );
        usage.rss_kib = 9 * 1024;
        let ok = performance(Some(&usage));
        assert_eq!((ok.level, ok.item.as_str()), (Level::Ok, "desempenho"));
        assert!(ok.detail.contains("9.0 MiB"), "{}", ok.detail);
        usage.rss_kib = 30 * 1024;
        let warn = performance(Some(&usage));
        assert_eq!(warn.level, Level::Warn);
        assert!(warn.detail.contains("limite 20"), "{}", warn.detail);
        assert_eq!(performance(None).level, Level::Warn);
    }

    #[test]
    fn report_has_one_line_per_item_and_fail_sets_the_exit_code() {
        let ok = check(Level::Ok, "binário", "/x/toolboxd", None);
        let warn = check(Level::Warn, "daemon", "não está rodando", Some("inicie"));
        let text = render(&[ok.clone(), warn.clone()]);
        assert!(text.contains("[OK   ] binário: /x/toolboxd\n"), "{text}");
        assert!(text.contains("[AVISO] daemon: não está rodando\n        dica: inicie\n"));
        assert!(text.ends_with("1 OK, 1 AVISO, 0 FALHA\n"));
        assert_eq!(exit_code(&[ok.clone(), warn.clone()]), ExitCode::SUCCESS);
        let fail = check(Level::Fail, "uinput", "negado", None);
        assert_eq!(exit_code(&[ok, warn, fail]), ExitCode::FAILURE);
    }

    #[test]
    fn udev_rule_is_compared_with_the_repository() {
        let p = PathBuf::from("/etc/udev/rules.d/70-toolbox.rules");
        assert_eq!(udev_rule(None).level, Level::Warn);
        let same = (p.clone(), Some(format!("{UDEV_RULE}\n")));
        assert_eq!(udev_rule(Some(&same)).level, Level::Ok);
        let other = (p.clone(), Some("KERNEL==\"uinput\"".into()));
        let c = udev_rule(Some(&other));
        assert_eq!(c.level, Level::Warn);
        assert!(
            !c.detail.contains("KERNEL"),
            "nunca o conteúdo: {}",
            c.detail
        );
        assert_eq!(udev_rule(Some(&(p, None))).level, Level::Warn);
    }

    #[test]
    fn hints_serve_the_release_package_too() {
        let other = (PathBuf::from("/etc/udev/rules.d/x"), Some("outra".into()));
        let checks = [
            studio(None, None),
            desktop_entries(None),
            udev_rule(None),
            udev_rule(Some(&other)),
            systemd("not-found", "inactive"),
        ];
        for c in checks {
            let hint = c.hint.expect("dica");
            assert!(hint.contains("./install-release.sh"), "{hint}");
            assert!(!hint.contains("packaging/"), "{hint}");
            assert_eq!(command_in(&hint), None, "{hint}");
        }
    }

    #[test]
    fn systemd_and_kwin_states() {
        assert_eq!(systemd("enabled", "active").level, Level::Ok);
        assert_eq!(systemd("disabled", "active").level, Level::Warn);
        assert_eq!(systemd("enabled", "inactive").level, Level::Warn);
        let missing = systemd("not-found", "inactive");
        assert_eq!(missing.hint.as_deref(), Some(INSTALL_HINT));
        assert_eq!(kwin(Some(true)).level, Level::Ok);
        assert_eq!(kwin(Some(false)).level, Level::Warn);
        assert_eq!(kwin(None).level, Level::Warn);
    }

    #[test]
    fn layer_shell_is_essential_and_data_control_optional() {
        let g = |names: &[&str]| -> io::Result<std::vec::IntoIter<String>> {
            Ok(names
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
                .into_iter())
        };
        let both = wayland(g(&["wl_compositor", LAYER_SHELL, DATA_CONTROL]));
        assert!(both.iter().all(|c| c.level == Level::Ok));
        let none = wayland(g(&["wl_compositor"]));
        assert_eq!(none[0].level, Level::Fail);
        assert_eq!(none[1].level, Level::Warn);
        let gone = wayland(Err::<std::vec::IntoIter<String>, _>(io::Error::other(
            "sem display",
        )));
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].level, Level::Fail);
        // O doctor diz por que o daemon deixa o mouse em paz fora do KDE Plasma Wayland.
        for c in [&none[0], &gone[0]] {
            assert!(c.detail.contains("não captura o mouse"), "{c:?}");
        }
    }

    #[test]
    fn hook_states() {
        let (p, exe) = (Path::new("/h/transcription"), Path::new("/bin/toolboxd"));
        let ours = |current| hook::HookState::Ours {
            target: exe.into(),
            current,
        };
        assert_eq!(hook_check(p, exe, ours(true)).level, Level::Ok);
        assert_eq!(hook_check(p, exe, ours(false)).level, Level::Warn);
        assert_eq!(
            hook_check(p, exe, hook::HookState::Absent).hint.as_deref(),
            Some("toolboxd handy-hook install")
        );
        assert_eq!(
            hook_check(p, exe, hook::HookState::Foreign).level,
            Level::Warn
        );
    }

    #[test]
    fn provider_lines_never_show_url_or_key() {
        let p = ProviderConfig {
            kind: toolbox_core::dictation::ProviderKind::OpenaiCompatible,
            base_url: "https://usuario:senha@api.example.com/v1".into(),
            model: "m".into(),
            secret: Some("nuvem".into()),
            consent: Some(true),
        };
        for r in [
            Ok(()),
            Err(ProbeError::NoConsent),
            Err(ProbeError::Provider(ProviderError::Auth)),
        ] {
            let c = provider_check("nuvem", &p, r);
            let all = format!("{c:?}");
            assert!(
                !all.contains("senha") && !all.contains("example.com"),
                "{all}"
            );
            assert!(c.detail.contains("remoto"), "{}", c.detail);
        }
        let local = ProviderConfig::local_ollama();
        let c = provider_check(
            "local",
            &local,
            Err(ProbeError::Provider(ProviderError::Network)),
        );
        assert_eq!(c.level, Level::Warn);
        assert!(c.detail.starts_with("ollama, local"), "{}", c.detail);
    }

    #[test]
    fn chatgpt_login_line_without_network_or_tokens() {
        use toolbox_linux::rewrite::chatgpt::LoginStatus;
        use toolbox_linux::rewrite::secrets::SecretError;
        let unused = chatgpt_check(None);
        assert_eq!(unused.level, Level::Ok);
        assert!(unused.detail.contains("não usado"));
        assert_eq!(
            chatgpt_check(Some(Ok(LoginStatus::NotRegistered))).level,
            Level::Warn
        );
        assert_eq!(
            chatgpt_check(Some(Err(SecretError::Locked))).level,
            Level::Warn
        );
        let ok = chatgpt_check(Some(Ok(LoginStatus::SignedIn {
            email: Some("pessoa@example.com".into()),
            plan_enabled: true,
            consent: true,
            expires_in: 1800,
            can_refresh: true,
        })));
        assert_eq!(ok.level, Level::Ok);
        assert_eq!(ok.detail, "conectado; token válido por 30 min");
        // O e-mail não aparece no relatório (pode ser colado em público).
        assert!(!render(&[ok]).contains("pessoa@"));
        let no_plan = chatgpt_check(Some(Ok(LoginStatus::SignedIn {
            email: None,
            plan_enabled: false,
            consent: true,
            expires_in: 10,
            can_refresh: true,
        })));
        assert_eq!(no_plan.level, Level::Warn);
        let dead = chatgpt_check(Some(Ok(LoginStatus::SignedIn {
            email: None,
            plan_enabled: true,
            consent: true,
            expires_in: -5,
            can_refresh: false,
        })));
        assert_eq!(dead.level, Level::Warn);
    }

    #[test]
    fn wallet_unavailable_is_not_reported_as_missing_login() {
        use toolbox_linux::rewrite::secrets::SecretError;
        let builtin = ProviderConfig::chatgpt_builtin();
        let c = provider_check(
            "chatgpt",
            &builtin,
            Err(ProbeError::Provider(ProviderError::SecretStore)),
        );
        assert_eq!(c.level, Level::Warn);
        assert!(
            c.detail.contains(crate::dictation::WALLET_HINT),
            "{}",
            c.detail
        );
        assert!(!c.hint.clone().unwrap_or_default().contains("chatgpt login"));
        for e in [
            SecretError::Unavailable,
            SecretError::Io("prazo".into()),
            SecretError::Locked,
        ] {
            let c = chatgpt_check(Some(Err(e)));
            assert_eq!(c.level, Level::Warn);
            assert_eq!(c.detail, crate::dictation::WALLET_HINT);
        }
    }

    #[test]
    fn chatgpt_without_consent_says_how_to_give_it_not_to_log_in() {
        let builtin = ProviderConfig::chatgpt_builtin();
        let c = provider_check("chatgpt", &builtin, Err(ProbeError::NoConsent));
        assert_eq!(c.level, Level::Warn);
        assert!(c.detail.contains("sem aceite"), "{}", c.detail);
        let hint = c.hint.clone().unwrap_or_default();
        assert!(
            hint.contains("chatgpt login") && hint.contains("consent = true"),
            "{hint}"
        );
        let revoked = ProviderConfig {
            consent: Some(false),
            ..builtin.clone()
        };
        let c = provider_check("chatgpt", &revoked, Err(ProbeError::NoConsent));
        assert!(c.detail.contains("consent = false"), "{}", c.detail);
        // Falta de login continua mandando fazer login.
        let c = provider_check(
            "chatgpt",
            &builtin,
            Err(ProbeError::Login(
                "sem login (toolboxd chatgpt login)".into(),
            )),
        );
        assert!(
            c.hint
                .unwrap_or_default()
                .contains("toolboxd chatgpt login")
        );
    }

    #[test]
    fn doctor_only_probes_providers_used_by_a_mode() {
        // Sem modo no Ollama: o `local` declarado não é contatado nem avisa.
        let src = r#"
            [dictation]
            default_provider = "nuvem"
            [dictation.providers.nuvem]
            kind = "openai_compatible"
            base_url = "https://api.exemplo.com/v1"
            model = "m"
            consent = true
            [dictation.providers.local]
            kind = "ollama"
            base_url = "http://127.0.0.1:11434"
            model = "qwen3:4b"
        "#;
        let config = Config::from_toml_str(src).expect("válido");
        let mut probed = Vec::new();
        let checks = provider_checks(&config, |name, _| {
            probed.push(name.to_owned());
            Err(ProbeError::Provider(ProviderError::Network))
        });
        assert_eq!(probed, ["nuvem"]);
        let local: Vec<_> = checks
            .iter()
            .filter(|c| c.item == "provedor local")
            .collect();
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].level, Level::Ok);
        assert!(
            checks
                .iter()
                .all(|c| !c.hint.as_deref().unwrap_or("").contains("ollama")),
            "{checks:?}"
        );

        // Um modo no Ollama: aí sim ele é testado e o aviso aparece.
        let src = format!("{src}\n[[dictation.modes]]\nid = \"topicos\"\nprovider = \"local\"\n");
        let config = Config::from_toml_str(&src).expect("válido");
        let mut probed = Vec::new();
        let checks = provider_checks(&config, |name, _| {
            probed.push(name.to_owned());
            Err(ProbeError::Provider(ProviderError::Network))
        });
        assert_eq!(probed, ["local", "nuvem"]);
        assert!(
            checks
                .iter()
                .any(|c| c.hint.as_deref().unwrap_or("").contains("ollama serve")),
            "{checks:?}"
        );
    }

    #[test]
    fn secrets_file_permissions() {
        let dir = std::env::temp_dir().join(format!("toolboxd-doctor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("secrets.toml");
        assert_eq!(secrets_file(Some(f.clone())).level, Level::Ok, "ausente");
        std::fs::write(&f, "nuvem = \"sk-nao-imprimir\"\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let bad = secrets_file(Some(f.clone()));
        assert_eq!(bad.level, Level::Fail);
        assert!(bad.detail.contains("644"), "{}", bad.detail);
        assert!(!format!("{bad:?}").contains("sk-nao"), "nunca o conteúdo");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let ok = secrets_file(Some(f));
        assert_eq!(ok.level, Level::Ok);
        assert!(ok.detail.contains("600"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn daemon_is_detected_by_connect_without_taking_the_lock() {
        let dir = std::env::temp_dir().join(format!("toolboxd-doctor-d-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("toolbox.sock");
        assert_eq!(daemon_state(&sock).level, Level::Warn, "sem socket");
        let srv = ipc::Server::bind(&sock).unwrap();
        assert_eq!(daemon_state(&sock).level, Level::Ok);
        drop(srv);
        assert_eq!(daemon_state(&sock).level, Level::Warn, "daemon saiu");
        // Socket velho (daemon morto): conexão recusada, não está rodando.
        let stale = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        drop(stale);
        assert!(sock.exists());
        assert_eq!(daemon_state(&sock).level, Level::Warn, "socket velho");
        // O doctor não segura o `toolbox.lock`: o daemon sobe logo depois dele.
        assert_eq!(daemon_state(&sock).level, Level::Warn);
        let srv = ipc::Server::bind(&sock).expect("daemon sobe");
        drop(srv);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_reports_desktop_entries() {
        let data = std::env::temp_dir().join(format!("toolboxd-doctor-kde-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let missing = desktop_entries(Some(&data));
        assert_eq!(missing.level, Level::Warn);
        assert!(missing.detail.contains("toolbox.desktop"), "{missing:?}");
        assert!(missing.hint.is_some());
        for entry in DESKTOP_ENTRIES {
            let path = data.join(entry);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        assert_eq!(desktop_entries(Some(&data)).level, Level::Ok);
        assert_eq!(desktop_entries(None).level, Level::Warn);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn doctor_handy_line_does_not_need_a_package_manager() {
        let missing = handy_found("handy", None, None);
        assert_eq!(missing.level, Level::Warn);
        let hint = missing.hint.as_deref().unwrap_or_default();
        assert!(hint.contains("PATH"), "{hint}");
        assert!(hint.contains("github.com/cjpais/Handy"), "{hint}");
        assert!(!hint.contains("AUR"), "dica presa ao Arch: {hint}");
        let found = handy_found("handy", Some(Path::new("/opt/handy/handy")), None);
        assert_eq!(found.level, Level::Ok);
        assert_eq!(found.detail, "/opt/handy/handy");
        let versioned = handy_found(
            "handy",
            Some(Path::new("/usr/bin/handy")),
            Some("handy-bin 0.10.2-1".into()),
        );
        assert_eq!(versioned.level, Level::Ok);
        assert_eq!(versioned.detail, "/usr/bin/handy (handy-bin 0.10.2-1)");
    }

    #[test]
    fn doctor_reports_studio_binary() {
        let dir = std::env::temp_dir().join(format!("doctor-studio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = studio(None, Some(dir.as_os_str()));
        assert_eq!(missing.level, Level::Warn);
        let bin = dir.join("toolbox-studio");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let found = studio(None, Some(dir.as_os_str()));
        assert_eq!(found.level, Level::Ok);
        assert_eq!(studio(None, None).level, Level::Warn);
        // Um irmão sem permissão de execução não mascara o do PATH nem passa por instalado.
        let beside = dir.join("ao-lado");
        std::fs::create_dir_all(&beside).unwrap();
        let plain = beside.join("toolbox-studio");
        std::fs::write(&plain, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        let daemon = beside.join("toolboxd");
        assert_eq!(studio(Some(&daemon), None).level, Level::Warn);
        let from_path = studio(Some(&daemon), Some(dir.as_os_str()));
        assert_eq!(from_path.level, Level::Ok);
        assert_eq!(from_path.detail, format!("{} instalado", bin.display()));
        // Ao lado do daemon basta, mesmo fora do PATH.
        assert_eq!(studio(Some(&dir.join("toolboxd")), None).level, Level::Ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_lists_missing_system_programs() {
        use std::os::unix::fs::DirBuilderExt as _;

        let dir = std::env::temp_dir().join(format!("doctor-programs-{}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let missing = system_programs(Some(dir.as_os_str()));
        assert_eq!(missing.level, Level::Warn);
        assert_eq!(missing.programs, ["tesseract", "spectacle"]);
        let bin = dir.join("tesseract");
        std::fs::write(
            &bin,
            "#!/bin/sh\n[ \"$1\" = --list-langs ] || exit 1\nprintf 'osd\\neng\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let one = system_programs(Some(dir.as_os_str()));
        assert_eq!(one.programs, ["spectacle"]);
        assert!(
            one.detail.contains("spectacle (captura de tela)"),
            "{}",
            one.detail
        );
        let bin = dir.join("spectacle");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let all = system_programs(Some(dir.as_os_str()));
        assert_eq!(all.level, Level::Ok);
        assert!(all.programs.is_empty());
        let tesseract = dir.join("tesseract");
        std::fs::write(
            &tesseract,
            "#!/bin/sh\n[ \"$1\" = --list-langs ] || exit 1\nprintf 'osd\\n'\n",
        )
        .unwrap();
        let needs_languages = system_programs(Some(dir.as_os_str()));
        std::fs::write(&tesseract, "#!/bin/sh\nexit 1\n").unwrap();
        let unavailable = system_programs(Some(dir.as_os_str()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(needs_languages.level, Level::Warn);
        assert_eq!(needs_languages.programs, ["tesseract-languages"]);
        assert_eq!(unavailable.level, Level::Warn);
        assert!(unavailable.programs.is_empty());
    }

    #[test]
    fn doctor_json_shape_and_no_secrets() {
        use toolbox_linux::rewrite::chatgpt::LoginStatus;
        let dir = std::env::temp_dir().join(format!("toolboxd-doctor-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secrets = dir.join("secrets.toml");
        std::fs::write(&secrets, "openai = \"sk-SEGREDO-123\"\n").unwrap();
        std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o644)).unwrap();
        let checks = vec![
            check(Level::Ok, "binário", "/usr/bin/toolboxd", None),
            chatgpt_check(Some(Ok(LoginStatus::NotRegistered))),
            secrets_file(Some(secrets.clone())),
            studio(None, None),
            system_programs(None),
        ];
        let json = to_json(&checks);
        assert!(!json.contains("sk-SEGREDO"), "{json}");
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let items = value.as_array().unwrap();
        assert_eq!(items.len(), 5);
        for item in items {
            for key in ["id", "título", "estado", "detalhe"] {
                assert!(item[key].is_string(), "{key}: {item}");
            }
            let keys = item.as_object().unwrap().len();
            let optional = ["comando", "programas"].map(|k| usize::from(item.get(k).is_some()));
            assert_eq!(keys, 4 + optional.iter().sum::<usize>());
        }
        assert_eq!(items[0]["id"], "binario");
        assert_eq!(items[0]["estado"], "ok");
        assert!(items[0].get("comando").is_none());
        assert_eq!(items[1]["id"], "login-chatgpt");
        assert_eq!(items[1]["estado"], "atenção");
        assert_eq!(items[1]["comando"], "toolboxd chatgpt login");
        assert_eq!(items[2]["estado"], "falta");
        assert_eq!(
            items[2]["comando"],
            format!("chmod 600 '{}'", secrets.display())
        );
        // Instalar depende de onde está o pacote: a dica explica, sem comando pronto.
        assert!(items[3].get("comando").is_none());
        assert_eq!(items[4]["id"], "programas-do-sistema");
        assert_eq!(items[4]["estado"], "atenção");
        assert_eq!(
            items[4]["programas"],
            serde_json::json!(["tesseract", "spectacle"])
        );
        assert!(items[4].get("comando").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
