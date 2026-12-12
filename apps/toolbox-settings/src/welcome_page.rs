//! "Primeiros passos": o `toolboxd doctor --json` como lista de verificação, cada pendência com
//! o botão que a resolve.
//!
//! O diagnóstico e as ações rodam numa thread, que pede um repinte quando termina; nada repinta
//! enquanto se espera. As ações passam por um [`Runner`] (argv, sem shell) que os testes trocam
//! por um falso; depois de qualquer ação o diagnóstico é refeito. A página só guarda e mostra o
//! que o diagnóstico já filtrou (sem segredos).

use std::ffi::OsString;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;
use toolbox_linux::rewrite::chatgpt::CONSENT_NOTICE;

use crate::{widgets, widgets_shell, window_style};

/// A regra udev do repositório, embutida: o instalador não deixa uma cópia em disco, então é
/// ela que a janela entrega ao `install` num arquivo anônimo (0600), pelo stdin.
pub const UDEV_RULE: &str = include_str!("../../../packaging/linux/70-toolbox.rules");
/// Destino da regra: o mesmo que o `toolboxd doctor` procura primeiro.
pub const UDEV_RULE_TARGET: &str = "/etc/udev/rules.d/70-toolbox.rules";
/// Página de download do Handy (as versões publicadas).
pub const HANDY_DOWNLOAD: &str = "https://github.com/cjpais/Handy/releases";

const PKEXEC: &str = "/usr/bin/pkexec";
/// O alcance real do `uaccess` no uinput, dito antes de pedir a senha.
const UDEV_SCOPE_WARNING: &str = "Atenção: a regra também permite que outros programas do seu \
     usuário, na sessão ativa, criem teclados e mouses virtuais (pelo /dev/uinput) e enviem \
     teclas e cliques.";
const UDEV_STEPS: [&[&str]; 3] = [
    &[
        "--disable-internal-agent",
        "/usr/bin/install",
        "-D",
        "-m",
        "644",
        "/proc/self/fd/0",
        UDEV_RULE_TARGET,
    ],
    &[
        "--disable-internal-agent",
        "/usr/bin/udevadm",
        "control",
        "--reload",
    ],
    &["--disable-internal-agent", "/usr/bin/udevadm", "trigger"],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Missing,
    Attention,
    Ok,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub state: State,
    pub detail: String,
    pub command: Option<String>,
    /// Programas do sistema que faltam (item "programas do sistema").
    pub programs: Vec<String>,
}

pub type Doctor = Arc<dyn Fn() -> Result<Vec<Card>, String> + Send + Sync>;

/// Entrada de uma ação, com a regra udev já preparada ou o consentimento já dado na janela.
#[derive(Debug)]
pub enum Input {
    Closed,
    File(File),
    Bytes(&'static [u8]),
}

/// Executa programa e argumentos sem shell. O falso registra o argv e a entrada entregue.
pub type Runner = Arc<dyn Fn(&[OsString], Input) -> Result<(), String> + Send + Sync>;

/// O [`Runner`] de verdade: `Command` com argv, sem shell, sem herdar o terminal.
pub fn run_argv(argv: &[OsString], input: Input) -> Result<(), String> {
    let (program, args) = argv.split_first().ok_or("comando vazio")?;
    let mut command = Command::new(program);
    let mut bytes = None;
    let stdin = match input {
        Input::Closed => Stdio::null(),
        Input::File(file) => Stdio::from(file),
        Input::Bytes(data) => {
            bytes = Some(data);
            Stdio::piped()
        }
    };
    let program = program.to_string_lossy();
    let mut child = command
        .args(args)
        .stdin(stdin)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("{program} não está instalado"),
            kind => format!("{program} não abriu ({kind:?})"),
        })?;
    let sent = bytes.is_none_or(|data| {
        child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(data).is_ok())
    });
    let status = child
        .wait()
        .map_err(|e| format!("{program}: erro ao aguardar ({:?})", e.kind()))?;
    if !status.success() {
        return Err(format!("{program} terminou com erro ({status})"));
    }
    sent.then_some(())
        .ok_or_else(|| format!("{program} não recebeu a entrada"))
}

/// O que resolve uma pendência.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Instala a regra udev com `pkexec`, depois de uma confirmação.
    Udev,
    /// Abre a página de download do Handy.
    HandyDownload,
    /// `toolboxd handy-hook install`.
    HandyHook,
    /// `systemctl --user start toolboxd`.
    StartService,
    /// O login do ChatGPT, com o aviso de consentimento.
    Login,
    /// Mostra o comando de instalação da distribuição (sem rodar `sudo` pela janela).
    Packages(Vec<String>),
}

impl Fix {
    /// O botão da ação; `None` quando a ação não é um botão (o comando para copiar).
    fn label(&self) -> Option<&'static str> {
        match self {
            Fix::Udev => Some("Instalar (pede a senha)"),
            Fix::HandyDownload => Some("Abrir a página do Handy"),
            Fix::HandyHook => Some("Ligar o ditado"),
            Fix::StartService => Some("Iniciar"),
            Fix::Login => Some("Entrar com ChatGPT"),
            Fix::Packages(_) => None,
        }
    }

    /// O comando do diagnóstico continua visível: o botão é só um atalho para ele. Nos outros
    /// casos o comando do diagnóstico é o do repositório (caminho relativo) e confundiria.
    fn keeps_doctor_command(&self) -> bool {
        matches!(self, Fix::Login)
    }
}

/// A ação que resolve um cartão, pelo id estável do diagnóstico.
pub fn fix_for(card: &Card) -> Option<Fix> {
    if card.state == State::Ok {
        return None;
    }
    match card.id.as_str() {
        "login-chatgpt" => Some(Fix::Login),
        "regra-udev" | "dev-uinput" => Some(Fix::Udev),
        id if id.starts_with("mouse") && card.detail.contains("70-toolbox.rules") => {
            Some(Fix::Udev)
        }
        "handy" => Some(Fix::HandyDownload),
        "hook-do-handy" if card.detail.starts_with("não instalado") => Some(Fix::HandyHook),
        "daemon" if card.detail.starts_with("não está rodando") => Some(Fix::StartService),
        "programas-do-sistema" if !card.programs.is_empty() => {
            Some(Fix::Packages(card.programs.clone()))
        }
        _ => None,
    }
}

fn argv(program: impl Into<OsString>, args: &[&str]) -> Vec<OsString> {
    std::iter::once(program.into())
        .chain(args.iter().map(OsString::from))
        .collect()
}

fn install_udev(runner: &Runner) -> Result<(), String> {
    // O install abre seu próprio fd 0 em procfs. O arquivo anônimo e selado chega por
    // herança, sem reabrir um nome em $XDG_RUNTIME_DIR, mesmo após a espera pela senha.
    let rule = toolbox_linux::sys::sealed_file(c"70-toolbox.rules", UDEV_RULE.as_bytes())
        .map_err(|e| format!("Não consegui preparar a regra ({:?}).", e.kind()))?;
    let [install, reload, trigger] = UDEV_STEPS.map(|args| argv(PKEXEC, args));
    runner(&install, Input::File(rule))
        .map_err(|e| format!("Não consegui copiar a regra udev. {e}."))?;
    runner(&reload, Input::Closed)
        .map_err(|e| format!("Regra instalada, mas não consegui recarregar o udev. {e}."))?;
    runner(&trigger, Input::Closed).map_err(|e| {
        format!("Regra instalada e recarregada, mas não consegui reaplicar as regras aos dispositivos. {e}.")
    })
}

fn run_fix(fix: &Fix, runner: &Runner, toolboxd: &Path) -> Result<(), String> {
    let (args, input) = match fix {
        Fix::Udev => return install_udev(runner),
        Fix::HandyDownload => (argv("xdg-open", &[HANDY_DOWNLOAD]), Input::Closed),
        Fix::HandyHook => (argv(toolboxd, &["handy-hook", "install"]), Input::Closed),
        Fix::StartService => (
            argv("systemctl", &["--user", "start", "toolboxd"]),
            Input::Closed,
        ),
        Fix::Login => (argv(toolboxd, &["chatgpt", "login"]), Input::Bytes(b"s\n")),
        Fix::Packages(_) => return Ok(()),
    };
    runner(&args, input)
}

/// O recado depois de uma ação.
fn outcome(fix: &Fix, result: &Result<(), String>) -> String {
    match (fix, result) {
        (Fix::Udev, Ok(())) => "Regra instalada. Saia da sessão e entre de novo para o mouse e \
                                o /dev/uinput valerem."
            .into(),
        (Fix::Udev, Err(e)) => e.clone(),
        (Fix::HandyDownload, Ok(())) => "Abri a página do Handy. Instale-o e teste de novo.".into(),
        (Fix::HandyHook, Ok(())) => "Ditado ligado ao Handy.".into(),
        (Fix::StartService, Ok(())) => "Serviço iniciado.".into(),
        (Fix::Login, Ok(())) => "Conectado ao ChatGPT.".into(),
        (Fix::Login, Err(_)) => {
            "O login não terminou. Rode `toolboxd chatgpt login` num terminal.".into()
        }
        (_, Ok(())) => "Feito.".into(),
        (_, Err(e)) => format!("Não deu certo: {e}."),
    }
}

/// A família da distribuição, para o comando de instalação dos pacotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distro {
    Arch,
    Debian,
    Fedora,
    Suse,
    Unknown,
}

impl Distro {
    /// A distribuição desta máquina, pelo `os-release`. Só lê o arquivo; nada roda.
    pub fn detect() -> Self {
        ["/etc/os-release", "/usr/lib/os-release"]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map_or(Distro::Unknown, |text| Self::from_os_release(&text))
    }

    /// `ID` primeiro, depois cada nome de `ID_LIKE` (CachyOS → arch, Kubuntu → ubuntu…).
    pub fn from_os_release(text: &str) -> Self {
        let field = |key: &str| {
            text.lines()
                .find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
                .map(|v| v.trim().trim_matches(['"', '\'']).to_ascii_lowercase())
                .unwrap_or_default()
        };
        let (id, like) = (field("ID"), field("ID_LIKE"));
        std::iter::once(id.as_str())
            .chain(like.split_whitespace())
            .find_map(|name| match name {
                "arch" => Some(Distro::Arch),
                "debian" | "ubuntu" => Some(Distro::Debian),
                "fedora" | "rhel" | "centos" => Some(Distro::Fedora),
                n if n == "suse" || n.starts_with("opensuse") || n == "sles" => Some(Distro::Suse),
                _ => None,
            })
            .unwrap_or(Distro::Unknown)
    }

    /// Os pacotes de um programa nesta distribuição (o OCR leva os dados de português e inglês).
    fn packages(self, program: &str) -> Vec<&str> {
        if matches!(program, "tesseract" | "tesseract-languages") {
            let (binary, por, eng) = match self {
                Distro::Arch => ("tesseract", "tesseract-data-por", "tesseract-data-eng"),
                Distro::Debian => ("tesseract-ocr", "tesseract-ocr-por", "tesseract-ocr-eng"),
                Distro::Fedora => (
                    "tesseract",
                    "tesseract-langpack-por",
                    "tesseract-langpack-eng",
                ),
                Distro::Suse => (
                    "tesseract-ocr",
                    "tesseract-ocr-traineddata-portuguese",
                    "tesseract-ocr-traineddata-english",
                ),
                Distro::Unknown => return Vec::new(),
            };
            return if program == "tesseract" {
                vec![binary, por, eng]
            } else {
                vec![por, eng]
            };
        }
        if self == Distro::Debian && program == "spectacle" {
            vec!["kde-spectacle"]
        } else {
            vec![program]
        }
    }

    /// O comando para colar no terminal; `None` quando a distribuição é desconhecida.
    pub fn install_command(self, programs: &[String]) -> Option<String> {
        let prefix = match self {
            Distro::Arch => "sudo pacman -S --needed",
            Distro::Debian => "sudo apt install",
            Distro::Fedora => "sudo dnf install",
            Distro::Suse => "sudo zypper install",
            Distro::Unknown => return None,
        };
        let packages: Vec<&str> = programs.iter().flat_map(|p| self.packages(p)).collect();
        Some(format!("{prefix} {}", packages.join(" ")))
    }
}

/// O `toolboxd` ao lado deste binário (instalação normal); sem ele, o do `PATH`.
fn toolboxd() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("toolboxd"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("toolboxd"))
}

/// Marca de "já passei pelos primeiros passos":
/// `$XDG_STATE_HOME/toolbox/welcome_done` (padrão `~/.local/state`).
pub fn marker_path() -> Option<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .map(|state| state.join("toolbox/welcome_done"))
}

/// `toolboxd doctor --json`, sem shell. O código de saída não importa: ele é diferente de zero
/// quando falta algo essencial, e a lista vem do mesmo jeito.
pub fn run_doctor(toolboxd: &Path) -> Result<Vec<Card>, String> {
    let output = Command::new(toolboxd)
        .args(["doctor", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "Não achei o toolboxd. Rode ./install-release.sh na pasta do release \
                 (compilando do código: scripts/install-user.sh) e teste de novo."
                    .to_owned()
            } else {
                format!("Não consegui rodar o diagnóstico ({:?}).", e.kind())
            }
        })?;
    parse(&String::from_utf8_lossy(&output.stdout))
}

pub fn parse(json: &str) -> Result<Vec<Card>, String> {
    let unreadable = || {
        "O diagnóstico respondeu num formato que não entendi. Atualize o toolboxd \
         (scripts/install-user.sh)."
            .to_owned()
    };
    let value: serde_json::Value = serde_json::from_str(json).map_err(|_| unreadable())?;
    let mut cards = value
        .as_array()
        .ok_or_else(unreadable)?
        .iter()
        .map(|item| {
            let text = |key: &str| item[key].as_str().map(str::to_owned);
            Some(Card {
                id: text("id")?,
                title: text("título")?,
                state: match item["estado"].as_str()? {
                    "ok" => State::Ok,
                    "atenção" => State::Attention,
                    "falta" => State::Missing,
                    _ => return None,
                },
                detail: text("detalhe")?,
                command: text("comando"),
                programs: item["programas"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter_map(|p| p.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(unreadable)?;
    // Estável: o que falta primeiro, na ordem do diagnóstico.
    cards.sort_by_key(|c| c.state);
    Ok(cards)
}

/// Roda `work` numa thread e pede um repinte quando ela termina. Se a thread não nascer, o
/// canal fecha e a página mostra a falha.
fn in_background<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("toolbox-welcome".into())
        .spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "thread dos primeiros passos");
    }
    rx
}

pub struct WelcomePage {
    doctor: Doctor,
    runner: Runner,
    toolboxd: PathBuf,
    distro: Distro,
    marker: Option<PathBuf>,
    pending: Option<Receiver<Result<Vec<Card>, String>>>,
    /// Uma ação terminou durante o diagnóstico. O próximo começa quando o atual entregar.
    refresh_pending: bool,
    report: Option<Result<Vec<Card>, String>>,
    /// Ação em andamento e o seu resultado, quando chegar.
    job: Option<(Fix, Receiver<Result<(), String>>)>,
    /// O aviso de consentimento está aberto.
    asking: bool,
    /// A confirmação da regra udev está aberta.
    confirming: bool,
    message: String,
}

impl std::fmt::Debug for WelcomePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WelcomePage").finish_non_exhaustive()
    }
}

/// O que a pessoa pediu num cartão.
enum Click {
    Fix(Fix),
    Copy,
}

impl WelcomePage {
    /// A página sobre o `toolboxd` instalado. Nada roda até ela ser mostrada, e nenhuma ação
    /// roda sem clique.
    pub fn new() -> Self {
        let mut page = Self::with(
            Arc::new(|| run_doctor(&toolboxd())),
            Arc::new(run_argv),
            marker_path(),
        );
        page.toolboxd = toolboxd();
        page.distro = Distro::detect();
        page
    }

    pub fn with(doctor: Doctor, runner: Runner, marker: Option<PathBuf>) -> Self {
        Self {
            doctor,
            runner,
            toolboxd: PathBuf::from("toolboxd"),
            distro: Distro::Unknown,
            marker,
            pending: None,
            refresh_pending: false,
            report: None,
            job: None,
            asking: false,
            confirming: false,
            message: String::new(),
        }
    }

    /// Para a captura no KWin isolado: distribuição fixa (Arch) e, com `confirm`, a confirmação
    /// da regra udev já aberta.
    #[cfg(test)]
    pub(crate) fn shot_options(&mut self, confirm: bool) {
        self.distro = Distro::Arch;
        self.confirming = confirm;
    }

    /// Primeira execução: a marca ainda não existe.
    pub fn first_run(&self) -> bool {
        self.marker.as_ref().is_some_and(|m| !m.exists())
    }

    fn retest(&mut self, ctx: &egui::Context) {
        if self.pending.is_none() {
            let doctor = self.doctor.clone();
            self.pending = Some(in_background(ctx, move || doctor()));
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.refresh_pending = self.pending.is_some();
        self.retest(ctx);
    }

    fn start(&mut self, ctx: &egui::Context, fix: Fix) {
        if self.job.is_some() {
            return;
        }
        self.message.clear();
        let (runner, toolboxd) = (self.runner.clone(), self.toolboxd.clone());
        let job = fix.clone();
        let rx = in_background(ctx, move || run_fix(&job, &runner, &toolboxd));
        self.job = Some((fix, rx));
    }

    /// Fim de uma ação: o recado e o diagnóstico refeito.
    fn finish(&mut self, ctx: &egui::Context, fix: &Fix, result: &Result<(), String>) {
        self.message = outcome(fix, result);
        self.refresh(ctx);
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(report) => {
                    self.report = Some(report);
                    self.pending = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.report = Some(Err("O diagnóstico parou no meio.".into()));
                    self.pending = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let finished = self.job.as_ref().and_then(|(_, rx)| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err("a ação parou no meio".into())),
            Err(TryRecvError::Empty) => None,
        });
        if let Some(result) = finished
            && let Some((fix, _)) = self.job.take()
        {
            self.finish(ctx, &fix, &result);
        }
        if self.pending.is_none() && std::mem::take(&mut self.refresh_pending) {
            self.retest(ctx);
        }
    }

    #[cfg(test)]
    fn wait(&mut self) {
        if let Some(rx) = self.pending.take() {
            self.report = rx.recv().ok();
        }
    }

    /// Espera a ação em andamento e o diagnóstico refeito depois dela.
    #[cfg(test)]
    fn wait_job(&mut self, ctx: &egui::Context) {
        if let Some((fix, rx)) = self.job.take() {
            let result = rx.recv().unwrap_or_else(|_| Err("canal fechado".into()));
            self.finish(ctx, &fix, &result);
        }
        self.wait();
    }

    fn write_marker(&mut self) {
        let Some(marker) = &self.marker else {
            return;
        };
        let written = marker
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(marker, ""));
        if let Err(e) = written {
            tracing::warn!(error = %e, "marca dos primeiros passos não gravada");
        }
    }

    /// `true` quando a pessoa pede para continuar.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let ctx = ui.ctx().clone();
        if self.report.is_none() {
            self.retest(&ctx);
        }
        self.poll(&ctx);
        let p = window_style::current();
        let mut proceed = false;
        let mut clicked = None;
        let mut retry = false;
        let can_retry = self.pending.is_none() && self.job.is_none();
        let busy = self.job.is_some();
        let diagnostics_ready = matches!(&self.report, Some(Ok(_)));
        let distro = self.distro;
        widgets::centered_column(ui, 860.0, |ui| {
            let (title, sentence) = match &self.report {
                Some(Ok(cards)) if cards.iter().all(|c| c.state == State::Ok) => (
                    "Está tudo pronto para usar.",
                    "Segure um botão lateral do mouse para começar.",
                ),
                Some(Ok(_)) => (
                    "Falta pouco para usar.",
                    "Use o botão de cada item marcado; o diagnóstico se refaz sozinho.",
                ),
                _ => ("Primeiros passos", "Vamos conferir se está tudo pronto."),
            };
            widgets_shell::page_header(ui, title, sentence);
            if let Some(Ok(cards)) = &self.report {
                progress(ui, cards);
            }
            if self.job.as_ref().is_some_and(|(fix, _)| *fix == Fix::Login) {
                ui.colored_label(p.muted, "Aguardando a autorização no navegador…");
            } else if self.job.is_some() {
                ui.colored_label(p.muted, "Resolvendo…");
            } else if !self.message.is_empty() {
                ui.colored_label(p.text, &self.message);
            }
            ui.add_space(12.0);

            // Reserva a faixa das ações para que permaneçam acessíveis ao rolar os cartões.
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() - 54.0).max(0.0))
                .show(ui, |ui| match &self.report {
                    Some(Ok(cards)) => {
                        // A regra udev resolve o mouse, o /dev/uinput e a própria regra: um
                        // botão só, no primeiro desses cartões.
                        let mut udev_button = true;
                        for (index, card) in cards.iter().enumerate() {
                            if index != 0 {
                                ui.add_space(4.0);
                            }
                            let fix = fix_for(card);
                            let repeated = fix == Some(Fix::Udev) && !udev_button;
                            udev_button &= fix != Some(Fix::Udev);
                            if let Some(click) = card_ui(ui, card, fix, repeated, busy, distro) {
                                clicked = Some(click);
                            }
                        }
                    }
                    report => {
                        ui.scope(|ui| {
                            ui.vertical_centered(|ui| {
                                match report {
                                    Some(Err(error)) => ui.colored_label(p.danger_text, error),
                                    _ => ui.colored_label(p.muted, "Verificando…"),
                                };
                                ui.add_space(8.0);
                                retry = retest_button(ui, can_retry);
                            });
                        });
                    }
                });
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::action_button(ui, "Continuar", true, 0.0).clicked() {
                    self.write_marker();
                    proceed = true;
                }
                if diagnostics_ready {
                    retry = retest_button(ui, can_retry);
                }
            });
        });
        if retry {
            self.message.clear();
            self.retest(&ctx);
        }
        match clicked {
            Some(Click::Fix(Fix::Login)) => self.asking = true,
            Some(Click::Fix(Fix::Udev)) => self.confirming = true,
            Some(Click::Fix(fix)) => self.start(&ctx, fix),
            Some(Click::Copy) => self.refresh(&ctx),
            None => {}
        }
        if self.asking {
            self.consent(&ctx);
        }
        if self.confirming {
            self.confirm_udev(&ctx);
        }
        proceed
    }

    /// Mostra, antes da senha, exatamente os comandos que vão rodar.
    fn confirm_udev(&mut self, ctx: &egui::Context) {
        let p = window_style::current();
        let commands = UDEV_STEPS.map(|args| format!("{PKEXEC} {}", args.join(" ")));
        let mut decision = None;
        let modal = egui::Modal::new(egui::Id::unique("welcome-udev"))
            .frame(window_style::card_frame(&p).inner_margin(20))
            .show(ctx, |ui| {
                ui.set_width(560.0);
                ui.heading("Liberar o mouse e o /dev/uinput");
                ui.colored_label(
                    p.muted,
                    "O sistema vai pedir a sua senha (pkexec), uma vez por comando, e rodar \
                     nesta ordem:",
                );
                ui.add_space(6.0);
                for command in &commands {
                    ui.label(
                        egui::RichText::new(command)
                            .monospace()
                            .size(12.0)
                            .color(p.text),
                    );
                }
                ui.add_space(6.0);
                ui.colored_label(
                    p.muted,
                    "A regra embutida substitui a que já estiver nesse destino. Ela libera os \
                     mouses e o /dev/uinput para a sessão ativa. Depois, saia da sessão e entre \
                     de novo.",
                );
                ui.add_space(6.0);
                ui.colored_label(p.muted, UDEV_SCOPE_WARNING);
                ui.add_space(6.0);
                ui.colored_label(
                    p.muted,
                    "A desinstalação padrão mantém a regra. Para removê-la, use \
                     ./uninstall-release.sh --remove-udev na pasta do release (instalado do \
                     código: apague o arquivo com sudo e recarregue o udev).",
                );
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::primary_button(ui, "Instalar a regra").clicked() {
                        decision = Some(true);
                    }
                    if widgets::secondary_button(ui, "Cancelar").clicked() {
                        decision = Some(false);
                    }
                });
            });
        if modal.should_close() && decision.is_none() {
            decision = Some(false);
        }
        if let Some(accepted) = decision {
            self.confirming = false;
            if accepted {
                self.start(ctx, Fix::Udev);
            }
        }
    }

    fn consent(&mut self, ctx: &egui::Context) {
        let p = window_style::current();
        let mut decision = None;
        let modal = egui::Modal::new(egui::Id::unique("welcome-consent"))
            .frame(window_style::card_frame(&p).inner_margin(20))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.heading("Entrar com ChatGPT");
                ui.colored_label(p.muted, CONSENT_NOTICE);
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::primary_button(ui, "Aceito e quero entrar").clicked() {
                        decision = Some(true);
                    }
                    if widgets::secondary_button(ui, "Cancelar").clicked() {
                        decision = Some(false);
                    }
                });
            });
        if modal.should_close() && decision.is_none() {
            decision = Some(false);
        }
        if let Some(accepted) = decision {
            self.asking = false;
            if accepted {
                self.start(ctx, Fix::Login);
            }
        }
    }
}

fn retest_button(ui: &mut egui::Ui, enabled: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        widgets::action_button(ui, "Testar de novo", false, 0.0)
    })
    .inner
    .clicked()
}

fn progress(ui: &mut egui::Ui, cards: &[Card]) {
    let p = window_style::current();
    let ready = cards.iter().filter(|c| c.state == State::Ok).count();
    ui.label(egui::RichText::new(format!("{ready} de {}", cards.len())).strong());
    let (track, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(track, 3, p.surface_2);
    if ready > 0 {
        let width = track.width() * ready as f32 / cards.len() as f32;
        ui.painter().rect(
            egui::Rect::from_min_size(track.min, egui::vec2(width, track.height())),
            3,
            p.accent,
            egui::Stroke::new(1.0, p.accent_ink),
            egui::StrokeKind::Inside,
        );
    }
    let next = cards.iter().find(|c| c.state != State::Ok);
    let text = next.map_or_else(
        || "Tudo pronto.".into(),
        |card| format!("Próximo passo: {}", card.title),
    );
    ui.colored_label(p.muted, egui::RichText::new(text).size(12.0));
}

/// O símbolo do estado, desenhado (não depende da fonte): ✓ pronto, ✗ falta, ! atenção. O
/// leitor de tela recebe o mesmo símbolo.
fn state_icon(ui: &mut egui::Ui, state: State, signal: egui::Color32) {
    let p = window_style::current();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
    let symbol = match state {
        State::Ok => "✓",
        State::Missing => "✗",
        State::Attention => "!",
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, symbol));
    let c = rect.center();
    let painter = ui.painter();
    painter.circle_filled(c, 10.0, signal);
    let ink = if state == State::Ok {
        p.accent_text
    } else {
        p.surface
    };
    let stroke = egui::Stroke::new(2.2, ink);
    let at = |x: f32, y: f32| c + egui::vec2(x, y);
    match state {
        State::Ok => {
            painter.line(vec![at(-4.5, 0.5), at(-1.5, 3.5), at(4.5, -3.5)], stroke);
        }
        State::Missing => {
            painter.line_segment([at(-3.5, -3.5), at(3.5, 3.5)], stroke);
            painter.line_segment([at(-3.5, 3.5), at(3.5, -3.5)], stroke);
        }
        State::Attention => {
            painter.line_segment([at(0.0, -5.0), at(0.0, 1.0)], stroke);
            painter.circle_filled(at(0.0, 4.5), 1.4, p.surface);
        }
    }
}

/// Uma verificação em linha, com o botão que resolve a pendência (`repeated`: o mesmo botão já
/// está num cartão acima).
fn card_ui(
    ui: &mut egui::Ui,
    card: &Card,
    fix: Option<Fix>,
    repeated: bool,
    busy: bool,
    distro: Distro,
) -> Option<Click> {
    let p = window_style::current();
    let (badge, ink, signal) = match card.state {
        State::Missing => ("Falta", p.danger_text, p.danger_text),
        State::Attention => ("Atenção", p.muted, p.muted),
        State::Ok => ("Pronto", p.text, p.accent),
    };
    let tint = signal.lerp_to_gamma(p.surface, 0.5);
    // Com botão, a dica do diagnóstico ("detalhe — dica") sai: ela manda rodar o comando que o
    // botão já roda, com o caminho do repositório.
    let detail = match &fix {
        Some(_) => card
            .detail
            .split_once(" — ")
            .map_or(&*card.detail, |(d, _)| d),
        None => &card.detail,
    };
    egui::Frame::new()
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 52.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    // Base opaca: o selo tem o mesmo contraste sobre qualquer painel.
                    let base = egui::Frame::new().fill(p.surface).corner_radius(13);
                    base.show(ui, |ui| {
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgba_unmultiplied(
                                tint.r(),
                                tint.g(),
                                tint.b(),
                                33,
                            ))
                            .corner_radius(13)
                            .inner_margin(egui::Margin::symmetric(9, 4))
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(badge).size(12.0).color(ink));
                            });
                    });
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        state_icon(ui, card.state, signal);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&card.title).size(14.0).color(p.text),
                            )
                            .truncate(),
                        );
                    });
                },
            );
            ui.colored_label(p.muted, egui::RichText::new(detail).size(12.0));
            let doctor_command = card
                .command
                .as_ref()
                .filter(|_| fix.as_ref().is_none_or(Fix::keeps_doctor_command));
            let copied = doctor_command.is_some_and(|command| {
                ui.add_space(8.0);
                command_box(ui, command)
            });
            let Some(fix) = fix else {
                return copied.then_some(Click::Copy);
            };
            if repeated {
                ui.colored_label(
                    p.muted,
                    egui::RichText::new("Resolve-se com o mesmo botão do item acima.").size(12.0),
                );
                return None;
            }
            match &fix {
                Fix::Packages(programs) => {
                    ui.add_space(8.0);
                    match distro.install_command(programs) {
                        Some(command) => {
                            ui.colored_label(
                                p.muted,
                                egui::RichText::new(
                                    "Instale num terminal (pede a senha de administrador):",
                                )
                                .size(12.0),
                            );
                            return command_box(ui, &command).then_some(Click::Copy);
                        }
                        None => {
                            let packages: Vec<&str> = programs
                                .iter()
                                .map(|name| match name.as_str() {
                                    "tesseract" => "Tesseract com dados de português ou inglês",
                                    "tesseract-languages" => {
                                        "dados de português ou inglês do Tesseract"
                                    }
                                    other => other,
                                })
                                .collect();
                            ui.colored_label(
                                p.muted,
                                egui::RichText::new(format!(
                                    "Instale pelo gerenciador de pacotes da sua distribuição: {}.",
                                    packages.join(", ")
                                ))
                                .size(12.0),
                            );
                        }
                    }
                    return None;
                }
                Fix::HandyDownload => {
                    ui.colored_label(
                        p.muted,
                        egui::RichText::new(
                            "O ditado usa o Handy, um app livre de voz para texto. Baixe a \
                             versão 0.10.2 ou mais nova, instale e teste de novo.",
                        )
                        .size(12.0),
                    );
                }
                _ => {}
            }
            let label = fix.label()?;
            ui.add_space(8.0);
            if ui
                .add_enabled_ui(!busy, |ui| widgets::action_button(ui, label, true, 0.0))
                .inner
                .clicked()
            {
                Some(Click::Fix(fix))
            } else {
                copied.then_some(Click::Copy)
            }
        })
        .inner
}

fn command_box(ui: &mut egui::Ui, command: &str) -> bool {
    let p = window_style::current();
    let mut copied = false;
    egui::Frame::new()
        .fill(p.bg)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 36.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if widgets::action_button(ui, "Copiar comando", false, 0.0).clicked() {
                        ui.ctx().copy_text(command.to_owned());
                        copied = true;
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(command)
                                    .monospace()
                                    .size(12.0)
                                    .color(p.text),
                            )
                            .truncate(),
                        );
                    });
                },
            );
        });
    copied
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const JSON: &str = r#"[
        {"id":"binario","título":"binário","estado":"ok","detalhe":"instalado"},
        {"id":"configuracao","título":"configuração","estado":"falta","detalhe":"inválida","comando":"sudo exemplo --com 'aspas'"},
        {"id":"login-chatgpt","título":"login ChatGPT","estado":"atenção","detalhe":"sem login"}
    ]"#;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum CapturedInput {
        Closed,
        Bytes(Vec<u8>),
        File {
            contents: String,
            mode: u32,
            links: u64,
            writable: bool,
        },
    }

    type Call = (Vec<OsString>, CapturedInput);

    struct Screen {
        ctx: egui::Context,
        page: WelcomePage,
        runs: Arc<AtomicUsize>,
        calls: Arc<Mutex<Vec<Call>>>,
        continued: bool,
    }

    impl Screen {
        fn new(marker: Option<PathBuf>) -> Self {
            Self::with_json(JSON, marker)
        }

        fn with_json(json: &'static str, marker: Option<PathBuf>) -> Self {
            Self::with_runner(json, marker, |_| Ok(()))
        }

        /// A página com um diagnóstico fixo e um executor falso que só registra o argv e
        /// responde com `answer`. Nada de verdade roda.
        fn with_runner(
            json: &'static str,
            marker: Option<PathBuf>,
            answer: fn(&[OsString]) -> Result<(), String>,
        ) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::window_fonts());
            ctx.enable_accesskit();
            let runs = Arc::new(AtomicUsize::new(0));
            let counter = runs.clone();
            let doctor: Doctor = Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                parse(json)
            });
            let calls = Arc::new(Mutex::new(Vec::new()));
            let log = calls.clone();
            let runner: Runner = Arc::new(move |argv, input| {
                use std::io::Read as _;
                use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
                let captured = match input {
                    Input::Closed => CapturedInput::Closed,
                    Input::Bytes(bytes) => CapturedInput::Bytes(bytes.to_vec()),
                    Input::File(mut file) => {
                        let mut contents = String::new();
                        file.read_to_string(&mut contents).unwrap();
                        let metadata = file.metadata().unwrap();
                        CapturedInput::File {
                            contents,
                            mode: metadata.permissions().mode() & 0o777,
                            links: metadata.nlink(),
                            writable: file.write_all(b"teste de selo").is_ok(),
                        }
                    }
                };
                log.lock().unwrap().push((argv.to_vec(), captured));
                answer(argv)
            });
            let mut page = WelcomePage::with(doctor, runner, marker);
            page.toolboxd = PathBuf::from("/opt/toolbox/toolboxd");
            Self {
                ctx,
                page,
                runs,
                calls,
                continued: false,
            }
        }

        fn argvs(&self) -> Vec<Vec<OsString>> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(a, _)| a.clone())
                .collect()
        }

        fn finish_job(&mut self) {
            let ctx = self.ctx.clone();
            self.page.wait_job(&ctx);
            self.frame(vec![]);
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 1600.0),
                )),
                events,
                ..Default::default()
            };
            let (page, continued) = (&mut self.page, &mut self.continued);
            let mut output = self.ctx.run_ui(raw, |ui| *continued |= page.ui(ui));
            output.textures_delta.clear();
            output
        }

        fn settle(&mut self) -> egui::FullOutput {
            self.frame(vec![]);
            self.page.wait();
            self.frame(vec![]);
            self.frame(vec![])
        }

        fn click(&mut self, label: &str) -> egui::FullOutput {
            let out = self.frame(vec![]);
            let pos = position(&out, label).unwrap_or_else(|| panic!("sem {label}"));
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![press(true)]);
            self.frame(vec![press(false)])
        }
    }

    fn position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        let update = output.platform_output.accesskit_update.as_ref()?;
        update.nodes.iter().find_map(|(_, node)| {
            let named = node.label() == Some(label) || node.value() == Some(label);
            let b = named.then(|| node.bounds()).flatten()?;
            Some(egui::pos2(
                ((b.x0 + b.x1) / 2.0) as f32,
                ((b.y0 + b.y1) / 2.0) as f32,
            ))
        })
    }

    #[test]
    fn welcome_colors_follow_theme() {
        use crate::ui_test;

        let luminance = |color| {
            let [r, g, b, _] = egui::Rgba::from(color).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        for p in [
            window_style::TOOLBOX,
            window_style::NOTURNO,
            window_style::BEGE,
        ] {
            let ctx = ui_test::context();
            let mut screen = Screen::new(None);
            screen.settle();
            let out = ui_test::frame(&ctx, 900.0, vec![], |ui| {
                window_style::set_current(ui.ctx(), p);
                screen.page.ui(ui);
            });
            for (badge, colors) in [
                ("Falta", [p.danger_text; 2]),
                ("Atenção", [p.muted; 2]),
                ("Pronto", [p.accent, p.text]),
            ] {
                let text = ui_test::texts(&out)
                    .find(|t| t.galley.text() == badge)
                    .unwrap();
                let ink = text.galley.job.sections[0].format.color;
                assert!(colors.contains(&ink), "{badge}: {ink:?}");
                let pill = ui_test::rectangles(&out)
                    .find(|r| {
                        r.fill.a() == 33 && r.rect.contains(text.visual_bounding_rect().center())
                    })
                    .expect("fundo do selo");
                let ink = luminance(ink);
                let paper = luminance(p.surface.blend(pill.fill));
                let ratio = (ink.max(paper) + 0.05) / (ink.min(paper) + 0.05);
                assert!(
                    ratio >= 4.5,
                    "{badge} em {:?}: contraste {ratio}",
                    p.surface
                );
            }
            assert!(ui_test::texts(&out).any(|t| t.galley.text() == "1 de 3"));
            assert!(ui_test::rectangles(&out).any(|r| r.fill == p.accent
                && (2.0..=8.0).contains(&r.rect.height())
                && r.rect.width() > 12.0));
        }
    }

    #[test]
    fn welcome_command_box_with_copy() {
        use crate::ui_test;
        let mut screen = Screen::new(None);
        let out = screen.settle();
        let command = "sudo exemplo --com 'aspas'";
        let text = ui_test::texts(&out)
            .find(|t| t.galley.text() == command)
            .unwrap();
        let copy = ui_test::bounds(&out, "Copiar comando");
        assert!(copy.left() > text.visual_bounding_rect().right());
        assert!((copy.center().y - text.visual_bounding_rect().center().y).abs() < 3.0);
        assert!(
            ui_test::rectangles(&out).any(|r| r.fill == window_style::current().bg
                && r.corner_radius.nw == 8
                && r.rect.contains_rect(copy))
        );
        let out = screen.click("Copiar comando");
        assert!(
            out.platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(command.into()))
        );
        assert!(position(&screen.frame(vec![]), "Copiar comando").is_some());
    }

    #[test]
    fn welcome_shows_cards_by_state() {
        let mut screen = Screen::new(None);
        let out = screen.settle();
        let y = |label: &str| {
            position(&out, label)
                .unwrap_or_else(|| panic!("sem {label}"))
                .y
        };
        assert!(position(&out, "Falta pouco para usar.").is_some());
        assert!(y("configuração") < y("login ChatGPT"));
        assert!(y("login ChatGPT") < y("binário"));
        for badge in ["Falta", "Atenção", "Pronto", "Entrar com ChatGPT"] {
            assert!(position(&out, badge).is_some(), "{badge}");
        }
    }

    #[test]
    fn copy_command_copies_exact_text() {
        let mut screen = Screen::new(None);
        screen.settle();
        let out = screen.click("Copiar comando");
        assert!(
            out.platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "sudo exemplo --com 'aspas'")),
            "{:?}",
            out.platform_output.commands
        );
    }

    #[test]
    fn retest_reruns_doctor() {
        let mut screen = Screen::new(None);
        screen.settle();
        screen.frame(vec![]);
        assert_eq!(screen.runs.load(Ordering::SeqCst), 1, "só uma vez ao abrir");
        screen.click("Testar de novo");
        screen.page.wait();
        assert_eq!(screen.runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn welcome_done_marker_written_on_continue() {
        let dir = std::env::temp_dir().join(format!("toolbox-welcome-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let marker = dir.join("toolbox/welcome_done");
        let mut screen = Screen::new(Some(marker.clone()));
        screen.settle();
        assert!(!marker.exists());
        screen.click("Continuar");
        assert!(screen.continued);
        assert!(marker.is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn doctor_missing_binary_shows_friendly_error() {
        let error = run_doctor(Path::new("/nao/existe/toolboxd")).unwrap_err();
        assert!(error.contains("./install-release.sh"), "{error}");
        assert!(error.contains("scripts/install-user.sh"), "{error}");
        let doctor: Doctor = Arc::new(move || run_doctor(Path::new("/nao/existe/toolboxd")));
        let mut screen = Screen::new(None);
        screen.page = WelcomePage::with(doctor, Arc::new(|_, _| Ok(())), None);
        let out = screen.settle();
        assert!(position(&out, &error).is_some());
        assert!(position(&out, "Testar de novo").is_some());
    }

    const BROKEN: &str = r#"[
        {"id":"dev-uinput","título":"/dev/uinput","estado":"falta","detalhe":"sem permissão — instale packaging/linux/70-toolbox.rules (uaccess) e entre de novo na sessão","comando":"sudo install -m644 packaging/linux/70-toolbox.rules /etc/udev/rules.d/"},
        {"id":"handy","título":"Handy","estado":"atenção","detalhe":"`handy` não encontrado: sem ditado"},
        {"id":"daemon","título":"daemon","estado":"atenção","detalhe":"não está rodando — systemctl --user start toolboxd (ou rode `toolboxd`)","comando":"systemctl --user start toolboxd"},
        {"id":"programas-do-sistema","título":"programas do sistema","estado":"atenção","detalhe":"faltam: tesseract (OCR), spectacle (captura de tela)","programas":["tesseract","spectacle"]},
        {"id":"login-chatgpt","título":"login ChatGPT","estado":"atenção","detalhe":"sem login","comando":"toolboxd chatgpt login"}
    ]"#;

    const HOOK: &str = r#"[
        {"id":"handy","título":"Handy","estado":"ok","detalhe":"/usr/bin/handy"},
        {"id":"hook-do-handy","título":"hook do Handy","estado":"atenção","detalhe":"não instalado (/x/hook): modos sem reescrita"}
    ]"#;

    fn owned(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| (*p).to_owned()).collect()
    }

    fn os_argv(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(OsString::from).collect()
    }

    #[test]
    fn welcome_nothing_runs_without_click() {
        let mut screen = Screen::with_json(BROKEN, None);
        let out = screen.settle();
        for _ in 0..5 {
            screen.frame(vec![]);
        }
        assert!(
            screen.calls.lock().unwrap().is_empty(),
            "{:?}",
            screen.argvs()
        );
        assert_eq!(screen.runs.load(Ordering::SeqCst), 1);
        for label in [
            "Instalar (pede a senha)",
            "Abrir a página do Handy",
            "Iniciar",
            "Entrar com ChatGPT",
        ] {
            assert!(position(&out, label).is_some(), "{label}");
        }
        // Com botão, o comando do repositório some; o do login continua.
        assert!(position(&out, "systemctl --user start toolboxd").is_none());
        assert!(
            position(
                &out,
                "sudo install -m644 packaging/linux/70-toolbox.rules /etc/udev/rules.d/"
            )
            .is_none()
        );
        assert!(position(&out, "toolboxd chatgpt login").is_some());
    }

    #[test]
    fn welcome_udev_confirms_then_runs_pkexec_argv() {
        let mut screen = Screen::with_json(BROKEN, None);
        screen.settle();
        let out = screen.click("Instalar (pede a senha)");
        assert!(
            screen.calls.lock().unwrap().is_empty(),
            "nada antes de confirmar"
        );
        let install = "/usr/bin/pkexec --disable-internal-agent /usr/bin/install -D -m 644 /proc/self/fd/0 /etc/udev/rules.d/70-toolbox.rules";
        let out = if position(&out, install).is_some() {
            out
        } else {
            screen.frame(vec![])
        };
        for shown in [
            install,
            "/usr/bin/pkexec --disable-internal-agent /usr/bin/udevadm control --reload",
            "/usr/bin/pkexec --disable-internal-agent /usr/bin/udevadm trigger",
        ] {
            assert!(
                position(&out, shown).is_some(),
                "a confirmação mostra {shown}"
            );
        }
        for said in [
            "substitui",
            "outros programas do seu usuário",
            "--remove-udev",
        ] {
            assert!(
                crate::ui_test::texts(&out).any(|t| t.galley.text().contains(said)),
                "a confirmação diz {said}"
            );
        }
        screen.click("Instalar a regra");
        screen.finish_job();
        let calls = screen.calls.lock().unwrap().clone();
        let argvs: Vec<_> = calls.iter().map(|(a, _)| a.clone()).collect();
        assert_eq!(
            argvs,
            vec![
                os_argv(&[
                    "/usr/bin/pkexec",
                    "--disable-internal-agent",
                    "/usr/bin/install",
                    "-D",
                    "-m",
                    "644",
                    "/proc/self/fd/0",
                    "/etc/udev/rules.d/70-toolbox.rules",
                ]),
                os_argv(&[
                    "/usr/bin/pkexec",
                    "--disable-internal-agent",
                    "/usr/bin/udevadm",
                    "control",
                    "--reload"
                ]),
                os_argv(&[
                    "/usr/bin/pkexec",
                    "--disable-internal-agent",
                    "/usr/bin/udevadm",
                    "trigger"
                ]),
            ]
        );
        for argv in &argvs {
            assert!(
                argv.iter()
                    .all(|a| !matches!(a.to_str(), Some("sh" | "bash" | "-c" | "/bin/sh"))),
                "sem shell: {argv:?}"
            );
        }
        assert_eq!(
            calls[0].1,
            CapturedInput::File {
                contents: UDEV_RULE.to_owned(),
                mode: 0o600,
                links: 0,
                writable: false
            },
            "regra embutida, anônima, selada e 0600"
        );
        assert!(
            calls[1..]
                .iter()
                .all(|(_, input)| *input == CapturedInput::Closed)
        );
        assert_eq!(screen.runs.load(Ordering::SeqCst), 2, "diagnóstico refeito");
        let out = screen.frame(vec![]);
        assert!(
            position(&out, &outcome(&Fix::Udev, &Ok(()))).is_some(),
            "avisa para sair e entrar de novo"
        );
        assert!(outcome(&Fix::Udev, &Ok(())).contains("Saia da sessão e entre de novo"));
    }

    #[test]
    fn welcome_udev_never_passes_a_runtime_path_to_the_elevated_install() {
        let mut screen = Screen::with_json(BROKEN, None);
        screen.settle();
        screen.click("Instalar (pede a senha)");
        screen.click("Instalar a regra");
        screen.finish_job();
        let argv = screen.argvs();
        assert_eq!(
            (
                argv[0].iter().any(|arg| arg == "/proc/self/fd/0"),
                argv.iter().all(|args| args[0] == "/usr/bin/pkexec"),
            ),
            (true, true),
            "origem vinculada ao descritor e pkexec absoluto"
        );
    }

    #[test]
    fn welcome_udev_reports_installed_rule_when_reload_fails() {
        let mut screen = Screen::with_runner(BROKEN, None, |argv| {
            if argv.iter().any(|arg| arg == "--reload") {
                Err("reload falhou".into())
            } else {
                Ok(())
            }
        });
        screen.settle();
        screen.click("Instalar (pede a senha)");
        screen.click("Instalar a regra");
        screen.finish_job();
        assert_eq!(screen.argvs().len(), 2);
        assert!(screen.page.message.contains("Regra instalada"));
        assert!(screen.page.message.contains("recarregar"));
        assert_eq!(screen.runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn welcome_rechecks_after_action_even_with_an_older_report_pending() {
        let mut screen = Screen::with_json(BROKEN, None);
        screen.settle();
        let runs = screen.runs.clone();
        screen.page.doctor = Arc::new(move || {
            runs.fetch_add(1, Ordering::SeqCst);
            let mut cards = parse(BROKEN)?;
            let daemon = cards.iter_mut().find(|card| card.id == "daemon").unwrap();
            daemon.state = State::Ok;
            daemon.detail = "rodando (soquete de teste)".into();
            daemon.command = None;
            Ok(cards)
        });
        let (old_tx, old_rx) = channel();
        screen.page.pending = Some(old_rx);
        screen.click("Iniciar");
        let (fix, result) = screen.page.job.take().unwrap();
        let (done_tx, done_rx) = channel();
        done_tx.send(result.recv().unwrap()).unwrap();
        screen.page.job = Some((fix, done_rx));
        screen.frame(vec![]);
        old_tx.send(parse(BROKEN)).unwrap();
        screen.frame(vec![]);
        screen.page.wait();
        assert_eq!(screen.runs.load(Ordering::SeqCst), 2);
        let out = screen.frame(vec![]);
        assert!(position(&out, "rodando (soquete de teste)").is_some());
        assert!(position(&out, "Iniciar").is_none());
    }

    #[test]
    fn welcome_login_only_runs_through_the_fake_after_consent() {
        let mut screen = Screen::with_json(BROKEN, None);
        // Mesmo que a página ignore o executor, este caminho jamais abre um processo.
        screen.page.toolboxd = PathBuf::from("/dev/null/toolboxd");
        screen.settle();
        screen.click("Entrar com ChatGPT");
        assert!(screen.argvs().is_empty());
        screen.click("Aceito e quero entrar");
        screen.finish_job();
        assert_eq!(
            screen.calls.lock().unwrap().as_slice(),
            &[(
                os_argv(&["/dev/null/toolboxd", "chatgpt", "login"]),
                CapturedInput::Bytes(b"s\n".to_vec()),
            )]
        );
        assert!(screen.page.message.contains("Conectado"));
        assert_eq!(screen.runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn welcome_udev_one_button_and_no_repo_hint() {
        const UDEV: &str = r#"[
            {"id":"mouse-leitura-sem-grab","título":"mouse","estado":"falta","detalhe":"sem permissão — instale packaging/linux/70-toolbox.rules (uaccess) e entre de novo na sessão"},
            {"id":"dev-uinput","título":"/dev/uinput","estado":"falta","detalhe":"Permission denied — instale packaging/linux/70-toolbox.rules (uaccess) e entre de novo na sessão"},
            {"id":"regra-udev","título":"regra udev","estado":"atenção","detalhe":"não encontrada — sudo install -m644 packaging/linux/70-toolbox.rules /etc/udev/rules.d/","comando":"sudo install -m644 packaging/linux/70-toolbox.rules /etc/udev/rules.d/"}
        ]"#;
        let mut screen = Screen::with_json(UDEV, None);
        let out = screen.settle();
        let update = out.platform_output.accesskit_update.as_ref().unwrap();
        let buttons = update
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some("Instalar (pede a senha)"))
            .count();
        assert_eq!(buttons, 1);
        assert!(
            position(&out, "Instalar (pede a senha)").unwrap().y
                < position(&out, "/dev/uinput").unwrap().y
        );
        assert!(position(&out, "sem permissão").is_some());
        assert!(position(&out, "não encontrada").is_some());
        assert!(!crate::ui_test::texts(&out).any(|t| t.galley.text().contains("packaging/linux")));
    }

    #[test]
    fn welcome_udev_cancel_runs_nothing() {
        let mut screen = Screen::with_json(BROKEN, None);
        screen.settle();
        screen.click("Instalar (pede a senha)");
        screen.click("Cancelar");
        for _ in 0..3 {
            screen.frame(vec![]);
        }
        assert!(screen.page.job.is_none());
        assert!(screen.calls.lock().unwrap().is_empty());
        assert_eq!(screen.runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn welcome_udev_failure_is_reported_and_retested() {
        let mut screen =
            Screen::with_runner(BROKEN, None, |_| Err("pkexec terminou com erro".into()));
        screen.settle();
        screen.click("Instalar (pede a senha)");
        screen.click("Instalar a regra");
        screen.finish_job();
        assert_eq!(screen.argvs().len(), 1, "para no primeiro erro");
        assert_eq!(screen.runs.load(Ordering::SeqCst), 2);
        let out = screen.frame(vec![]);
        assert!(screen.page.message.contains("Não consegui copiar"));
        assert!(position(&out, &screen.page.message).is_some());
    }

    #[test]
    fn welcome_buttons_run_their_argv_and_retest() {
        let cases: [(&'static str, &str, Vec<OsString>); 3] = [
            (
                BROKEN,
                "Abrir a página do Handy",
                os_argv(&["xdg-open", HANDY_DOWNLOAD]),
            ),
            (
                BROKEN,
                "Iniciar",
                os_argv(&["systemctl", "--user", "start", "toolboxd"]),
            ),
            (
                HOOK,
                "Ligar o ditado",
                os_argv(&["/opt/toolbox/toolboxd", "handy-hook", "install"]),
            ),
        ];
        for (json, label, argv) in cases {
            let mut screen = Screen::with_json(json, None);
            screen.settle();
            screen.click(label);
            screen.finish_job();
            assert_eq!(screen.argvs(), vec![argv], "{label}");
            assert_eq!(
                screen.runs.load(Ordering::SeqCst),
                2,
                "{label}: diagnóstico refeito"
            );
        }
    }

    #[test]
    fn welcome_packages_show_distro_command_to_copy() {
        let mut screen = Screen::with_json(BROKEN, None);
        screen.page.distro = Distro::Arch;
        let out = screen.settle();
        let command =
            "sudo pacman -S --needed tesseract tesseract-data-por tesseract-data-eng spectacle";
        assert!(position(&out, command).is_some());
        let copy = ui_copy_near(&out, command);
        let press = |pressed| egui::Event::PointerButton {
            pos: copy,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        screen.frame(vec![egui::Event::PointerMoved(copy)]);
        screen.frame(vec![press(true)]);
        let out = screen.frame(vec![press(false)]);
        assert!(
            out.platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(command.into()))
        );
        assert!(
            screen.calls.lock().unwrap().is_empty(),
            "nada de sudo pela janela"
        );
        screen.page.wait();
        assert_eq!(screen.runs.load(Ordering::SeqCst), 2, "diagnóstico refeito");

        let mut screen = Screen::with_json(BROKEN, None);
        let out = screen.settle();
        assert!(
            position(
                &out,
                "Instale pelo gerenciador de pacotes da sua distribuição: Tesseract com dados de português ou inglês, spectacle."
            )
            .is_some()
        );
    }

    /// O "Copiar comando" na mesma linha de `command`.
    fn ui_copy_near(out: &egui::FullOutput, command: &str) -> egui::Pos2 {
        let line = position(out, command).unwrap().y;
        let update = out.platform_output.accesskit_update.as_ref().unwrap();
        update
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some("Copiar comando"))
            .filter_map(|(_, n)| n.bounds())
            .map(|b| egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
            .find(|p| (p.y - line).abs() < 6.0)
            .expect("Copiar comando na linha")
    }

    #[test]
    fn welcome_state_icons_are_check_and_cross() {
        let mut screen = Screen::new(None);
        let out = screen.settle();
        for symbol in ["✓", "✗", "!"] {
            assert!(position(&out, symbol).is_some(), "{symbol}");
        }
    }

    #[test]
    fn welcome_checkmark_has_contrast_in_both_color_schemes() {
        use egui::epaint::{ColorMode, Shape};
        for p in [window_style::ADESIVO, window_style::ADESIVO_ESCURO] {
            let ctx = crate::ui_test::context();
            let out = crate::ui_test::frame(&ctx, 900.0, vec![], |ui| {
                window_style::set_current(ui.ctx(), p);
                state_icon(ui, State::Ok, p.accent);
            });
            let dot = out
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    Shape::Circle(circle) if circle.radius == 10.0 => Some(circle.fill),
                    _ => None,
                })
                .unwrap();
            let mark = out
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    Shape::Path(path) if path.points.len() == 3 => match path.stroke.color {
                        ColorMode::Solid(ink) => Some(ink),
                        _ => None,
                    },
                    _ => None,
                })
                .unwrap();
            let ratio = window_style::contrast_ratio(dot, mark);
            assert!(ratio >= 3.0, "contraste do ✓: {ratio:.2}:1");
        }
    }

    #[test]
    fn distro_from_os_release() {
        let cases = [
            ("ID=cachyos\nID_LIKE=arch\n", Distro::Arch),
            ("ID=arch\n", Distro::Arch),
            ("ID=ubuntu\nID_LIKE=debian\n", Distro::Debian),
            ("ID=neon\nID_LIKE=\"ubuntu debian\"\n", Distro::Debian),
            ("ID=fedora\n", Distro::Fedora),
            (
                "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n",
                Distro::Suse,
            ),
            ("ID=nixos\n", Distro::Unknown),
            ("", Distro::Unknown),
        ];
        for (text, distro) in cases {
            assert_eq!(Distro::from_os_release(text), distro, "{text}");
        }
        let programs = owned(&["tesseract", "spectacle"]);
        assert_eq!(
            Distro::Debian.install_command(&programs).unwrap(),
            "sudo apt install tesseract-ocr tesseract-ocr-por tesseract-ocr-eng kde-spectacle"
        );
        assert_eq!(
            Distro::Fedora
                .install_command(&owned(&["spectacle"]))
                .unwrap(),
            "sudo dnf install spectacle"
        );
        assert!(Distro::Unknown.install_command(&programs).is_none());
        assert_eq!(
            Distro::Arch
                .install_command(&owned(&["tesseract-languages"]))
                .unwrap(),
            "sudo pacman -S --needed tesseract-data-por tesseract-data-eng"
        );
    }

    #[test]
    fn fixes_by_card() {
        let cards = parse(BROKEN).unwrap();
        let fixes: Vec<_> = cards.iter().map(fix_for).collect();
        assert_eq!(
            fixes,
            vec![
                Some(Fix::Udev),
                Some(Fix::HandyDownload),
                Some(Fix::StartService),
                Some(Fix::Packages(owned(&["tesseract", "spectacle"]))),
                Some(Fix::Login),
            ]
        );
        let ok = Card {
            state: State::Ok,
            ..cards[0].clone()
        };
        assert_eq!(fix_for(&ok), None);
        let hook = parse(HOOK).unwrap();
        assert_eq!(fix_for(&hook[0]), Some(Fix::HandyHook));
    }

    #[test]
    fn real_runner_uses_argv_without_shell() {
        assert!(run_argv(&os_argv(&["true"]), Input::Closed).is_ok());
        assert!(run_argv(&os_argv(&["false"]), Input::Closed).is_err());
        // Um argumento com metacaracteres chega literal: sem shell, nada é interpretado.
        assert!(run_argv(&os_argv(&["test", "a;b", "=", "a;b"]), Input::Closed).is_ok());
        assert!(
            run_argv(&os_argv(&["/nao/existe/programa"]), Input::Closed)
                .unwrap_err()
                .contains("não está instalado")
        );
        assert!(run_argv(&[], Input::Closed).is_err());
    }
}
