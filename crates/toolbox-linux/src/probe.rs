//! Sondagens só de leitura para o diagnóstico (`toolboxd doctor`): globais anunciados pelo
//! compositor Wayland e donos de nomes no D-Bus da sessão. Nada aqui cria surface, agarra
//! dispositivo ou altera estado; cada consulta tem prazo.

use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle};

/// Prazo das consultas D-Bus do diagnóstico.
pub const DBUS_TIMEOUT: Duration = Duration::from_secs(2);
/// Prazo da conexão e do roundtrip com o compositor.
pub const WAYLAND_TIMEOUT: Duration = Duration::from_secs(2);
/// Prazo de cada comando externo do diagnóstico (`systemctl`, `pacman`).
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);

/// Interface de um global e a versão anunciada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Global {
    pub interface: String,
    pub version: u32,
}

/// Estado vazio: só a lista inicial de globais interessa (um roundtrip).
struct Registry;

impl Dispatch<WlRegistry, GlobalListContents> for Registry {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Conecta ao compositor (`WAYLAND_DISPLAY`) e devolve os globais anunciados, em no máximo
/// [`WAYLAND_TIMEOUT`]: um compositor travado não trava o diagnóstico. O roundtrip roda numa
/// thread própria; no prazo, ela é abandonada (o `doctor` termina logo depois).
pub fn wayland_globals() -> io::Result<Vec<Global>> {
    wayland_globals_within(WAYLAND_TIMEOUT, read_globals)
}

fn wayland_globals_within(
    timeout: Duration,
    read: fn() -> io::Result<Vec<Global>>,
) -> io::Result<Vec<Global>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("toolbox-probe-wl".into())
        .spawn(move || {
            let _ = tx.send(read());
        })?;
    rx.recv_timeout(timeout).unwrap_or_else(|_| {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "o compositor não respondeu no prazo",
        ))
    })
}

fn read_globals() -> io::Result<Vec<Global>> {
    let connection = Connection::connect_to_env().map_err(io::Error::other)?;
    let (globals, _queue) =
        registry_queue_init::<Registry>(&connection).map_err(io::Error::other)?;
    Ok(globals
        .contents()
        .clone_list()
        .into_iter()
        .map(|g| Global {
            interface: g.interface,
            version: g.version,
        })
        .collect())
}

/// `Some(true)` se alguém possui `name` no barramento da sessão; `None` sem barramento ou se o
/// prazo acabou.
pub fn dbus_name_has_owner(name: &str) -> Option<bool> {
    crate::handy::name_has_owner(name, DBUS_TIMEOUT)
}

/// Roda `command` sem stdin nem stderr e devolve o código e o stdout se ele terminar em até
/// `timeout`; senão mata o grupo dele e devolve `Err` (`TimedOut`). Para saídas curtas (o
/// stdout é lido depois do fim: um programa que escreva mais que o buffer do pipe estoura o
/// prazo). O `stderr` do [`Output`] vem sempre vazio.
pub fn command_output(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = crate::handy::spawn_retrying(command)?;
    let status = match crate::handy::wait_command(&mut child, timeout) {
        Ok(status) => status,
        Err(e) => {
            crate::handy::terminate(&mut child);
            return Err(e);
        }
    };
    let mut out = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout.read_to_end(&mut out)?;
    }
    Ok(Output {
        status,
        stdout: out,
        stderr: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn stuck_compositor_does_not_hang_the_probe() {
        fn stuck() -> io::Result<Vec<Global>> {
            std::thread::sleep(Duration::from_secs(5));
            Ok(Vec::new())
        }
        fn quick() -> io::Result<Vec<Global>> {
            Ok(vec![Global {
                interface: "wl_compositor".into(),
                version: 6,
            }])
        }
        let t = Instant::now();
        let e = wayland_globals_within(Duration::from_millis(100), stuck).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(
            wayland_globals_within(Duration::from_secs(2), quick)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn command_output_has_a_deadline() {
        let out = command_output(
            Command::new("/bin/sh").args(["-c", "echo inactive; exit 3"]),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(out.stdout, b"inactive\n", "saída mesmo com código != 0");
        assert_eq!(out.status.code(), Some(3));
        let t = Instant::now();
        let e = command_output(
            Command::new("/bin/sh").args(["-c", "sleep 10"]),
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(command_output(&mut Command::new("/nao/existe"), Duration::from_secs(1)).is_err());
    }
}
