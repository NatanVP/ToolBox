//! Executa ações sem shell, sem capturar conteúdo de clipboard ou ditado.
//!
//! Programas externos (`launch`, `open_url`, `open_path`) nascem do gerenciador de usuário do
//! systemd, num serviço transitório `app-toolbox-<nome>-<aleatório>.service` criado por
//! `systemd-run --user`. Assim eles **não** herdam o sandbox da unidade do `toolboxd`
//! (`NoNewPrivileges`, `ProtectSystem`, `PrivateTmp`): um Konsole aberto pelo menu consegue usar
//! `sudo`, e o app sobrevive a um reinício do daemon. Modo serviço, não `--scope`: um escopo
//! colocaria o próprio processo filho do daemon (já dentro do sandbox) em outra unidade. Sem
//! `systemd-run`, ou se ele falhar, o programa é iniciado direto pelo daemon (comportamento
//! antigo). Nos dois casos o argv vai literal, sem shell.
//!
//! O `systemd-run` roda com `--no-block` (só enfileira o início da unidade) e o daemon espera no
//! máximo [`SYSTEMD_RUN_DEADLINE`]: a thread de trabalho, que também atende o ditado, nunca fica
//! presa até o prazo D-Bus de 25 s se o gerenciador de usuário demorar. Passado o prazo, o
//! `systemd-run` segue com o recolhedor e **não** há queda para o spawn direto (o app poderia
//! abrir duas vezes).

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use toolbox_core::Action;

use crate::handy::{Handy, detach, quiet_command, spawn_retrying, wait_command};

/// Espera máxima pelo `systemd-run --no-block`, que normalmente volta em milissegundos.
pub const SYSTEMD_RUN_DEADLINE: Duration = Duration::from_secs(3);
use crate::keyboard::KeySink;

/// Executa uma ação; erros são devolvidos ao laço do daemon para integração.
pub fn run(action: &Action, keys: &dyn KeySink, handy: &mut Handy) -> io::Result<()> {
    run_with(action, keys, handy, &Launcher::from_env())
}

/// [`run`] com o lançador escolhido (os testes usam um `systemd-run` falso).
pub fn run_with(
    action: &Action,
    keys: &dyn KeySink,
    handy: &mut Handy,
    launcher: &Launcher,
) -> io::Result<()> {
    action
        .validate()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "ação inválida"))?;
    match action {
        Action::Keys { combo } => keys.send_combo(combo),
        Action::Dictation { mode } => handy.toggle(*mode),
        Action::DictationCancel => handy.cancel(),
        _ => launcher.spawn(external_command(action)?),
    }
}

/// O auxiliar acompanha o daemon no mesmo diretório; não depende do PATH do systemd.
pub fn settings_command(config_path: Option<&Path>) -> io::Result<Command> {
    let program = std::env::current_exe()?.with_file_name("toolbox-settings");
    let mut command = quiet_command(&program.to_string_lossy());
    if let Some(path) = config_path {
        command.arg("--config").arg(path);
    }
    Ok(command)
}

/// Como os programas externos são iniciados.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launcher {
    /// Caminho do `systemd-run`; `None` = sempre spawn direto.
    systemd_run: Option<PathBuf>,
    /// Espera máxima pelo `systemd-run` (os testes encurtam).
    deadline: Duration,
}

impl Launcher {
    /// `systemd-run` do `PATH`, se houver.
    pub fn from_env() -> Self {
        Launcher {
            systemd_run: std::env::var_os("PATH").and_then(|p| find_in_path(&p, "systemd-run")),
            deadline: SYSTEMD_RUN_DEADLINE,
        }
    }

    /// Sempre spawn direto, filho do daemon.
    pub fn direct() -> Self {
        Launcher {
            systemd_run: None,
            deadline: SYSTEMD_RUN_DEADLINE,
        }
    }

    /// Usa este `systemd-run`.
    pub fn systemd_run(path: impl Into<PathBuf>) -> Self {
        Launcher {
            systemd_run: Some(path.into()),
            deadline: SYSTEMD_RUN_DEADLINE,
        }
    }

    /// Troca a espera máxima pelo `systemd-run`.
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Inicia `command` (programa e argumentos; o resto do `Command` é ignorado no modo
    /// systemd). Volta assim que o programa foi entregue ao systemd ou iniciado.
    pub fn spawn(&self, command: Command) -> io::Result<()> {
        if let Some(systemd_run) = &self.systemd_run {
            let mut transient = quiet_command(&systemd_run.to_string_lossy());
            transient.args(systemd_run_args(
                command.get_program(),
                command.get_args(),
                &random_suffix(),
            ));
            // `--no-block`: só enfileira o início; a espera é limitada por `self.deadline`.
            match spawn_retrying(&mut transient) {
                Ok(mut child) => match wait_command(&mut child, self.deadline) {
                    Ok(status) if status.success() => return Ok(()),
                    Ok(status) => tracing::warn!(
                        source = "actions",
                        code = ?status.code(),
                        "systemd-run falhou; iniciando direto pelo daemon"
                    ),
                    Err(e) => {
                        // Não se sabe se a unidade foi criada: sem queda para o direto.
                        tracing::warn!(
                            source = "actions",
                            kind = ?e.kind(),
                            "systemd-run não respondeu no prazo; seguindo sem esperar"
                        );
                        return detach(child, "actions");
                    }
                },
                Err(e) => tracing::warn!(
                    source = "actions",
                    kind = ?e.kind(),
                    "systemd-run indisponível; iniciando direto pelo daemon"
                ),
            }
        }
        let mut command = command;
        detach(spawn_retrying(&mut command)?, "actions")
    }
}

/// Argumentos do `systemd-run` para um serviço transitório com `program args…`.
fn systemd_run_args<'a>(
    program: &OsStr,
    args: impl Iterator<Item = &'a OsStr>,
    suffix: &str,
) -> Vec<OsString> {
    let unit = format!("--unit=app-toolbox-{}-{suffix}", unit_label(program));
    let mut v: Vec<OsString> = [
        "--user",
        "--collect",
        "--quiet",
        "--no-block",
        // Sem isto o serviço começaria em `/`; um terminal aberto pelo menu deve abrir em `~`.
        "--property=WorkingDirectory=~",
        unit.as_str(),
        // Fim das opções: nada do argv do usuário é lido como opção do systemd-run.
        "--",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    v.push(program.to_owned());
    v.extend(args.map(OsStr::to_owned));
    v
}

/// Nome do programa só com caracteres válidos em nome de unidade (`[A-Za-z0-9_]`; o resto
/// vira `_`), no máximo 32. Ex.: `/usr/bin/org.kde.konsole` → `org_kde_konsole`.
fn unit_label(program: &OsStr) -> String {
    let base = Path::new(program)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let label: String = base
        .chars()
        .take(32)
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if label.is_empty() {
        "app".into()
    } else {
        label
    }
}

/// 8 dígitos hexadecimais: um nome de unidade por lançamento (`--collect` limpa depois).
fn random_suffix() -> String {
    use std::io::Read;
    let mut b = [0u8; 4];
    let from_kernel = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    if from_kernel.is_err() {
        // Sem /dev/urandom: relógio e pid bastam (colisão só faz o systemd-run falhar e cair
        // no spawn direto).
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or_default();
        b = (nanos ^ std::process::id().rotate_left(16)).to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Primeiro `name` executável nos diretórios absolutos de `path`.
pub(crate) fn find_in_path(path: &OsStr, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn external_command(action: &Action) -> io::Result<Command> {
    match action {
        Action::Launch { command } => {
            let (program, args) = command
                .split_first()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "launch vazio"))?;
            let mut command = if program == "toolbox-settings" {
                settings_command(None)?
            } else {
                quiet_command(program)
            };
            command.args(args);
            Ok(command)
        }
        Action::OpenUrl { url } => {
            let mut command = quiet_command("xdg-open");
            command.arg(url);
            Ok(command)
        }
        Action::OpenPath { path } => {
            // xdg-open não aceita um caminho começando com '-'. Não usa shell
            // nem '--' (que não é aceito por todas as versões do xdg-open).
            let path = std::path::Path::new(path);
            let absolute = if path.is_absolute() {
                path.to_owned()
            } else {
                std::env::current_dir()?.join(path)
            };
            let mut command = quiet_command("xdg-open");
            command.arg(absolute);
            Ok(command)
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ação sem processo externo",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handy::test_support::FakeHandy;
    use std::ffi::OsStr;
    use std::sync::Mutex;
    use toolbox_core::DictationMode;

    #[derive(Default)]
    struct FakeKeys(Mutex<Vec<String>>);
    impl KeySink for FakeKeys {
        fn send_combo(&self, combo: &str) -> io::Result<()> {
            self.0.lock().expect("teclas falsas").push(combo.into());
            Ok(())
        }
    }

    #[test]
    fn settings_launcher_uses_sibling_and_literal_config_argument() {
        let path = Path::new("/tmp/config com espaços.toml");
        let command = settings_command(Some(path)).unwrap();
        assert_eq!(
            Path::new(command.get_program()),
            std::env::current_exe()
                .unwrap()
                .with_file_name("toolbox-settings")
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec![OsStr::new("--config"), path.as_os_str()]
        );
        let action = Action::Launch {
            command: vec!["toolbox-settings".into()],
        };
        assert_eq!(
            external_command(&action).unwrap().get_program(),
            command.get_program()
        );
    }

    #[test]
    fn keys_and_dictation_use_their_fixed_interfaces() {
        let keys = FakeKeys::default();
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        run(
            &Action::Keys {
                combo: "ctrl+v".into(),
            },
            &keys,
            &mut handy,
        )
        .expect("teclas");
        assert_eq!(*keys.0.lock().expect("combos"), ["ctrl+v"]);
        assert!(fixture.args().is_empty());
        run(
            &Action::Dictation {
                mode: DictationMode::PostProcess,
            },
            &keys,
            &mut handy,
        )
        .expect("ditado falso");
        assert!(handy.is_recording());
        run(&Action::DictationCancel, &keys, &mut handy).expect("cancelar falso");
        assert!(!handy.is_recording());
        assert_eq!(fixture.args(), ["--toggle-post-process", "--cancel"]);
    }

    #[test]
    fn invalid_actions_are_rejected_before_any_side_effect() {
        let keys = FakeKeys::default();
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        for action in [
            Action::Launch { command: vec![] },
            Action::OpenUrl {
                url: "file:///tmp/teste".into(),
            },
            Action::Keys { combo: "".into() },
        ] {
            assert_eq!(
                run(&action, &keys, &mut handy)
                    .expect_err("inválida")
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert!(keys.0.lock().expect("combos").is_empty());
        assert!(fixture.args().is_empty());
    }

    #[test]
    fn key_sink_errors_are_propagated() {
        struct BrokenKeys;
        impl KeySink for BrokenKeys {
            fn send_combo(&self, _: &str) -> io::Result<()> {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "teclado falso indisponível",
                ))
            }
        }
        let mut handy = Handy::new("/não-executar".into());
        assert_eq!(
            run(
                &Action::Keys {
                    combo: "ctrl+v".into()
                },
                &BrokenKeys,
                &mut handy
            )
            .expect_err("erro do teclado")
            .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn xdg_open_receives_one_literal_argument_without_shell() {
        let url = "https://example.invalid/a?x=$(id)&y=;echo";
        let command = external_command(&Action::OpenUrl { url: url.into() }).expect("URL");
        assert_eq!(command.get_program(), "xdg-open");
        assert_eq!(command.get_args().collect::<Vec<_>>(), [OsStr::new(url)]);
        let command = external_command(&Action::OpenPath {
            path: "-arquivo com espaços".into(),
        })
        .expect("caminho");
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(command.get_program(), "xdg-open");
        assert_eq!(args.len(), 1);
        assert_eq!(
            args[0],
            std::env::current_dir()
                .expect("cwd")
                .join("-arquivo com espaços")
        );
    }

    #[test]
    fn launch_executes_literal_argv_without_shell() {
        let fixture = FakeHandy::new("exit 0", false);
        let sentinel = fixture.dir.path().join("nao-criar");
        let dangerous = format!("$(touch {})", sentinel.display());
        let action = Action::Launch {
            command: vec![
                fixture.binary.to_string_lossy().into_owned(),
                "um argumento com espaços".into(),
                dangerous.clone(),
                "; false".into(),
            ],
        };
        let mut handy = fixture.controller();
        run_with(
            &action,
            &FakeKeys::default(),
            &mut handy,
            &Launcher::direct(),
        )
        .expect("launch");
        // Só o teste espera o arquivo do filho destacado; o produto não faz polling.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while fixture.args().len() < 3 {
            assert!(
                std::time::Instant::now() < deadline,
                "filho não registrou argv"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            fixture.args(),
            ["um argumento com espaços", &dangerous, "; false"]
        );
        assert!(!sentinel.exists());
    }

    #[test]
    fn missing_launch_binary_returns_not_found() {
        let fixture = FakeHandy::new("exit 0", false);
        let mut handy = fixture.controller();
        let action = Action::Launch {
            command: vec![
                fixture
                    .dir
                    .path()
                    .join("inexistente")
                    .to_string_lossy()
                    .into_owned(),
            ],
        };
        assert_eq!(
            run_with(
                &action,
                &FakeKeys::default(),
                &mut handy,
                &Launcher::direct()
            )
            .expect_err("ausente")
            .kind(),
            io::ErrorKind::NotFound
        );
        // Com um systemd-run que falha, a queda para o spawn direto devolve o mesmo erro.
        let failing = FakeHandy::new("exit 1", false);
        assert_eq!(
            run_with(
                &action,
                &FakeKeys::default(),
                &mut handy,
                &Launcher::systemd_run(&failing.binary)
            )
            .expect_err("ausente")
            .kind(),
            io::ErrorKind::NotFound
        );
    }

    /// Só o teste espera o arquivo de log de um filho destacado.
    fn wait_lines(fixture: &FakeHandy, n: usize) -> Vec<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while fixture.args().len() < n {
            assert!(std::time::Instant::now() < deadline, "argv não registrado");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        fixture.args()
    }

    #[test]
    fn launch_goes_through_a_transient_user_service() {
        let systemd_run = FakeHandy::new("exit 0", false);
        let action = Action::Launch {
            command: vec![
                "/usr/bin/org.kde.konsole".into(),
                "--workdir".into(),
                "$(id); --user".into(),
            ],
        };
        let mut handy = systemd_run.controller();
        run_with(
            &action,
            &FakeKeys::default(),
            &mut handy,
            &Launcher::systemd_run(&systemd_run.binary),
        )
        .expect("systemd-run falso");
        let args = systemd_run.args();
        let (opts, argv) = args.split_at(args.iter().position(|a| a == "--").expect("--"));
        assert_eq!(
            &opts[..5],
            [
                "--user",
                "--collect",
                "--quiet",
                "--no-block",
                "--property=WorkingDirectory=~"
            ]
        );
        let unit = opts[5].strip_prefix("--unit=").expect("--unit");
        let suffix = unit
            .strip_prefix("app-toolbox-org_kde_konsole-")
            .expect("nome da unidade");
        assert_eq!(suffix.len(), 8);
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            argv,
            [
                "--",
                "/usr/bin/org.kde.konsole",
                "--workdir",
                "$(id); --user"
            ]
        );
        // open_url passa pelo mesmo caminho, com o xdg-open.
        run_with(
            &Action::OpenUrl {
                url: "https://example.invalid/".into(),
            },
            &FakeKeys::default(),
            &mut handy,
            &Launcher::systemd_run(&systemd_run.binary),
        )
        .expect("open_url");
        let args = systemd_run.args();
        assert_eq!(
            &args[args.len() - 2..],
            ["xdg-open", "https://example.invalid/"]
        );
        assert!(
            args.iter()
                .any(|a| a.starts_with("--unit=app-toolbox-xdg_open-"))
        );
    }

    #[test]
    fn failing_or_missing_systemd_run_falls_back_to_direct_spawn() {
        let target = FakeHandy::new("exit 0", false);
        let failing = FakeHandy::new("exit 1", false);
        let action = Action::Launch {
            command: vec![target.binary.to_string_lossy().into_owned(), "a b".into()],
        };
        let mut handy = target.controller();
        run_with(
            &action,
            &FakeKeys::default(),
            &mut handy,
            &Launcher::systemd_run(&failing.binary),
        )
        .expect("queda para o direto");
        assert_eq!(wait_lines(&target, 1), ["a b"]);
        assert!(!failing.args().is_empty(), "systemd-run foi tentado");
        let missing = target.dir.path().join("sem-systemd-run");
        run_with(
            &action,
            &FakeKeys::default(),
            &mut handy,
            &Launcher::systemd_run(missing),
        )
        .expect("sem systemd-run");
        assert_eq!(wait_lines(&target, 2), ["a b", "a b"]);
    }

    #[test]
    fn slow_systemd_run_does_not_block_nor_double_launch() {
        let target = FakeHandy::new("exit 0", false);
        let slow = FakeHandy::new("sleep 5", false);
        let action = Action::Launch {
            command: vec![target.binary.to_string_lossy().into_owned(), "x".into()],
        };
        let mut handy = target.controller();
        let started = std::time::Instant::now();
        run_with(
            &action,
            &FakeKeys::default(),
            &mut handy,
            &Launcher::systemd_run(&slow.binary).with_deadline(Duration::from_millis(200)),
        )
        .expect("prazo do systemd-run não é erro");
        assert!(started.elapsed() < Duration::from_secs(2), "esperou demais");
        // O script falso registra o argv logo ao nascer; com a máquina carregada (vários builds
        // em paralelo), o bash pode levar segundos para subir. O prazo só limita a falha.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while slow.args().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!slow.args().is_empty(), "systemd-run foi tentado");
        std::thread::sleep(Duration::from_millis(300));
        assert!(target.args().is_empty(), "sem queda para o spawn direto");
    }

    #[test]
    fn unit_names_are_sanitized_and_path_search_needs_exec_bit() {
        assert_eq!(
            unit_label(OsStr::new("/opt/Meu App!/bin/ação.sh")),
            "a__o_sh"
        );
        assert_eq!(unit_label(OsStr::new("")), "app");
        assert_eq!(unit_label(OsStr::new(&"x".repeat(80))).len(), 32);
        let fixture = FakeHandy::new("exit 0", false);
        let dir = fixture.dir.path();
        std::fs::write(dir.join("nao-exec"), "").expect("arquivo");
        let path = std::env::join_paths(["relativo".as_ref(), dir]).expect("PATH");
        assert_eq!(find_in_path(&path, "nao-exec"), None);
        assert_eq!(
            find_in_path(&path, "handy falso"),
            Some(fixture.binary.clone())
        );
    }

    /// Ao vivo: `cargo test -p toolbox-linux live_launch -- --ignored --nocapture`, de
    /// preferência dentro de um serviço com o sandbox do toolboxd. `TOOLBOX_LIVE_LAUNCH` troca o
    /// programa (padrão `sleep 20`); a unidade criada é impressa para conferir e parar.
    #[test]
    #[ignore = "ao vivo: cria um serviço transitório no gerenciador de usuário"]
    fn live_launch_runs_in_an_app_toolbox_unit() {
        let argv: Vec<String> = std::env::var("TOOLBOX_LIVE_LAUNCH")
            .unwrap_or_else(|_| "sleep 20".into())
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let label = unit_label(OsStr::new(&argv[0]));
        let launcher = Launcher::from_env();
        assert!(launcher.systemd_run.is_some(), "sem systemd-run no PATH");
        let mut handy = Handy::new("/não-executar".into());
        run_with(
            &Action::Launch { command: argv },
            &FakeKeys::default(),
            &mut handy,
            &launcher,
        )
        .expect("launch");
        let out = Command::new("systemctl")
            .args(["--user", "list-units", "--plain", "--no-legend"])
            .arg(format!("app-toolbox-{label}-*"))
            .output()
            .expect("systemctl");
        let units = String::from_utf8_lossy(&out.stdout);
        println!("{units}");
        assert!(units.contains(&format!("app-toolbox-{label}-")), "{units}");
    }
}
