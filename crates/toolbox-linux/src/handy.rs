//! Controle do Handy externo pelo CLI oficial, sem shell ou gravação nos testes.
//!
//! O estado é presumido: o CLI 0.10.2 não oferece start/stop/status idempotentes.
//! O modo que iniciou a gravação é guardado e o mesmo flag a encerra. Falha de
//! transporte deixa o estado desconhecido; o próximo `toggle()` tenta `--cancel`
//! para ressincronizar e recusa o gesto (nunca adivinha se deveria começar ou
//! parar). **O chamador deve chamar `cancel()` quando um toggle de parada falhar**,
//! para o microfone não continuar gravando até o próximo gesto.
//!
//! A prontidão observada na inicialização é a posse do nome D-Bus da instância,
//! não a confirmação de que o microfone começou a gravar. Nenhuma saída do Handy
//! (incluindo texto ditado) é registrada.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::{fs::MetadataExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_lite::{StreamExt, future};
use toolbox_core::DictationMode;

use crate::handy_log::HandyLog;

/// Prazo de cada chamada do CLI (`--toggle-*`, `--cancel`) e das consultas D-Bus.
const TIMEOUT: Duration = Duration::from_secs(3);
/// Prazo de `--start-hidden`: o Handy carrega WebKit e o modelo na partida.
const START_TIMEOUT: Duration = Duration::from_secs(12);
/// Nome D-Bus do plugin single-instance do Handy (verificado no 0.10.2).
pub const INSTANCE_NAME: &str = "com.pais.handy.SingleInstance";
// Protege também chamadas feitas por objetos Handy distintos no mesmo daemon.
static CALL_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssumedState {
    Idle,
    /// Gravando, iniciado com este modo; parar usa o mesmo flag.
    Recording(DictationMode),
    Unknown,
}

/// Flag do CLI para um modo. Todo ditado do ToolBox usa `--toggle-transcription`;
/// `--toggle-post-process` fica só para compatibilidade com `mode = "post_process"`.
fn toggle_flag(mode: DictationMode) -> &'static str {
    match mode {
        DictationMode::Plain => "--toggle-transcription",
        DictationMode::PostProcess => "--toggle-post-process",
        // D12: modos do ToolBox gravam como o normal; a reescrita é no hook.
        DictationMode::Mode(_) => "--toggle-transcription",
    }
}

/// O cancelamento ressincronizou o estado. O próximo gesto pode iniciar a gravação.
#[derive(Debug)]
pub struct HandyResynced;

impl std::fmt::Display for HandyResynced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("estado do Handy ressincronizado com --cancel; repita o gesto")
    }
}

impl std::error::Error for HandyResynced {}

/// Resolve o executável do Handy como o daemon o chama. Um caminho (com `/`) vale como está,
/// se for executável; um nome simples (o padrão é `handy`) é procurado no `PATH` e depois em
/// `~/.local/bin`, `/usr/local/bin` e `/usr/bin`, que podem faltar no `PATH` do systemd --user.
/// Não executa nada.
pub fn resolve_binary(binary: &str) -> Option<PathBuf> {
    resolve_binary_in(
        binary,
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn resolve_binary_in(binary: &str, path: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    if binary.contains('/') {
        let candidate = PathBuf::from(binary);
        let mut dir = OsString::from(candidate.parent()?);
        if dir.is_empty() {
            dir.push(".");
        }
        let name = candidate.file_name()?.to_str()?;
        return crate::actions::find_in_path(&dir, name)
            .or_else(|| is_executable(&candidate).then_some(candidate));
    }
    if binary.is_empty() {
        return None;
    }
    let mut fallback = OsString::new();
    if let Some(home) = home.filter(|h| !h.is_empty()) {
        fallback.push(Path::new(home).join(".local/bin"));
        fallback.push(":");
    }
    fallback.push("/usr/local/bin:/usr/bin");
    path.and_then(|p| crate::actions::find_in_path(p, binary))
        .or_else(|| crate::actions::find_in_path(&fallback, binary))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Controlador serializado do CLI. O executável é resolvido a cada chamada por
/// [`resolve_binary`]: o Handy instalado depois do daemon subir é achado sem reinício.
#[derive(Debug)]
pub struct Handy {
    /// Como está no config (`handy.binary`): nome a procurar ou caminho.
    binary: String,
    state: AssumedState,
    started: Option<Child>,
    timeout: Duration,
    start_timeout: Duration,
    proc_root: PathBuf,
    /// `None` só nos testes, para um Handy real na sessão não interferir.
    instance_name: Option<String>,
}

impl Handy {
    pub fn new(binary: String) -> Self {
        Self {
            binary,
            state: AssumedState::Idle,
            started: None,
            timeout: TIMEOUT,
            start_timeout: START_TIMEOUT,
            proc_root: "/proc".into(),
            instance_name: Some(INSTANCE_NAME.into()),
        }
    }

    /// Inicia (com `mode`) ou para (com o modo que iniciou) a gravação. O estado
    /// presumido só muda após uma chamada bem-sucedida.
    ///
    /// Em estado desconhecido, tenta `--cancel` para ressincronizar e **recusa**
    /// este gesto mesmo que o cancelamento funcione: o próximo toggle já parte de
    /// "parado". Se um toggle de parada falhar, chame `cancel()`.
    pub fn toggle(&mut self, mode: DictationMode) -> io::Result<()> {
        self.toggle_with_log(mode, None::<fn() -> io::Result<HandyLog>>)
            .map(|_| ())
    }

    /// Alterna a gravação e, no início, devolve um observador opcional de prontidão.
    /// A leitura do log nunca impede o toggle nem atrasa a parada.
    pub fn toggle_observed(&mut self, mode: DictationMode) -> io::Result<Option<HandyLog>> {
        self.toggle_with_log(mode, Some(HandyLog::open_default))
    }

    fn toggle_with_log(
        &mut self,
        mode: DictationMode,
        open_log: Option<impl FnOnce() -> io::Result<HandyLog>>,
    ) -> io::Result<Option<HandyLog>> {
        let _guard = lock()?;
        if self.state == AssumedState::Unknown {
            return match self.cancel_locked() {
                Ok(()) => Err(io::Error::other(HandyResynced)),
                Err(error) => Err(io::Error::new(
                    error.kind(),
                    "estado do Handy desconhecido e o cancelamento falhou",
                )),
            };
        }
        let (flag, next) = match self.state {
            AssumedState::Recording(started) => (toggle_flag(started), AssumedState::Idle),
            _ => (toggle_flag(mode), AssumedState::Recording(mode)),
        };
        let result = if next == AssumedState::Idle {
            // Parar nunca inicia o Handy: se ele não está rodando, não grava.
            match self.running() {
                Ok(true) => self.invoke(flag).map(|()| None),
                Ok(false) => {
                    self.state = AssumedState::Idle;
                    return Ok(None);
                }
                Err(error) => Err(error),
            }
        } else {
            self.ensure_running().and_then(|()| {
                let log = open_log.and_then(|open| open().ok());
                self.invoke(flag).map(|()| log)
            })
        };
        match result {
            Ok(log) => {
                self.state = next;
                Ok(log)
            }
            Err(error) => {
                self.state = AssumedState::Unknown;
                tracing::warn!(source = "handy", kind = ?error.kind(), "falha ao alternar ditado");
                Err(error)
            }
        }
    }

    /// Saída de emergência; não inicia o aplicativo se ele não está rodando.
    /// Em falha, o estado fica desconhecido.
    pub fn cancel(&mut self) -> io::Result<()> {
        let _guard = lock()?;
        self.cancel_locked()
    }

    /// Para comandos explícitos do usuário (ex.: `toolboxd ctl`): envia `--cancel`
    /// e zera a presunção para "parado" **mesmo se o cancelamento falhar**; o
    /// erro ainda é devolvido para ser registrado.
    pub fn resync(&mut self) -> io::Result<()> {
        let _guard = lock()?;
        let result = self.cancel_locked();
        self.state = AssumedState::Idle;
        result
    }

    /// Indica somente a última presunção local; não consulta o microfone.
    /// Não use para decisões de segurança (ex.: decidir se é preciso cancelar).
    pub fn is_recording(&self) -> bool {
        matches!(self.state, AssumedState::Recording(_))
    }

    /// Marca a presunção local como parada quando o próprio Handy encerrou uma gravação de janela
    /// (o hook entregou o texto antes de um segundo toggle do ToolBox).
    pub fn mark_idle(&mut self) {
        if let Ok(_guard) = lock()
            && matches!(self.state, AssumedState::Recording(_))
        {
            self.state = AssumedState::Idle;
        }
    }

    fn cancel_locked(&mut self) -> io::Result<()> {
        let result = self.running().and_then(|running| {
            if running {
                self.invoke("--cancel")
            } else {
                Ok(())
            }
        });
        match result {
            Ok(()) => {
                self.state = AssumedState::Idle;
                Ok(())
            }
            Err(error) => {
                self.state = AssumedState::Unknown;
                tracing::warn!(source = "handy", kind = ?error.kind(), "falha ao cancelar ditado");
                Err(error)
            }
        }
    }

    fn running(&mut self) -> io::Result<bool> {
        if let Some(child) = self.started.as_mut() {
            if child.try_wait()?.is_none() {
                return Ok(true);
            }
            self.started.take();
        }
        // Preferência: a instância é quem possui o nome D-Bus. Sem barramento ou
        // sem dono (ex.: ainda iniciando), cai para a busca em /proc.
        if let Some(name) = self.instance_name.as_deref()
            && name_has_owner(name, self.timeout) == Some(true)
        {
            return Ok(true);
        }
        let binary = fs::canonicalize(self.program()?)?;
        let uid = fs::metadata("/proc/self")?.uid();
        for entry in fs::read_dir(&self.proc_root)? {
            let Ok(entry) = entry else {
                continue;
            };
            if entry.file_name().to_string_lossy().parse::<u32>().is_err() {
                continue;
            }
            let process = entry.path();
            if fs::metadata(&process).is_ok_and(|m| m.uid() == uid)
                && fs::read_link(process.join("exe"))
                    .is_ok_and(|exe| same_executable(&exe, &binary))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn ensure_running(&mut self) -> io::Result<()> {
        if self.running()? {
            return Ok(());
        }
        let deadline = Instant::now() + self.start_timeout;
        // Assina antes de criar o processo: não perde a publicação do nome.
        // Conexão e AddMatch também têm prazo; sem barramento, um CLI falso ou
        // segunda instância ainda pode terminar com sucesso.
        let monitor = startup_monitor(self.timeout.min(self.start_timeout));
        let mut child = spawn_retrying(
            quiet_command(&self.program()?.to_string_lossy()).arg("--start-hidden"),
        )?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        match wait_startup(&mut child, monitor, remaining) {
            Ok(()) => {
                if child.try_wait()?.is_none() {
                    self.started = Some(child);
                }
                Ok(())
            }
            Err(error) => {
                if matches!(child.try_wait(), Ok(None)) {
                    // Não mata um Handy lento: ele pode terminar de subir e a
                    // próxima tentativa o encontra pelo nome D-Bus ou em /proc.
                    detach(child, "handy")?;
                }
                if error.kind() == io::ErrorKind::TimedOut {
                    Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "inicialização do Handy excedeu o prazo; tente de novo",
                    ))
                } else {
                    Err(error)
                }
            }
        }
    }

    /// O executável a chamar agora; `NotFound` se o Handy não estiver instalado.
    fn program(&self) -> io::Result<PathBuf> {
        resolve_binary(&self.binary).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Handy não encontrado (instale-o ou ajuste handy.binary)",
            )
        })
    }

    fn invoke(&self, flag: &str) -> io::Result<()> {
        let mut child =
            spawn_retrying(quiet_command(&self.program()?.to_string_lossy()).arg(flag))?;
        let result = wait_command(&mut child, self.timeout);
        if result.is_err() {
            terminate(&mut child);
        }
        result.and_then(success)
    }
}

impl Drop for Handy {
    fn drop(&mut self) {
        // Handy é aplicativo externo: não encerra o app quando o daemon sai.
        if let Some(child) = self.started.take()
            && let Err(error) = detach(child, "handy")
        {
            tracing::warn!(source = "handy", kind = ?error.kind(), "falha ao recolher processo externo");
        }
    }
}

fn lock() -> io::Result<std::sync::MutexGuard<'static, ()>> {
    CALL_LOCK
        .lock()
        .map_err(|_| io::Error::other("controle Handy indisponível"))
}

/// `/proc/<pid>/exe` ganha o sufixo " (deleted)" quando o binário é atualizado
/// com o Handy aberto; ainda é a mesma instalação.
fn same_executable(exe: &Path, binary: &Path) -> bool {
    if exe == binary {
        return true;
    }
    exe.to_str()
        .and_then(|exe| exe.strip_suffix(" (deleted)"))
        .is_some_and(|exe| Path::new(exe) == binary)
}

pub(super) fn quiet_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    command
}

fn success(status: ExitStatus) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("CLI Handy terminou sem sucesso"))
    }
}

fn pidfd(child: &Child) -> io::Result<fs::File> {
    // SAFETY: pid do filho ainda não recolhido; syscall não acessa memória Rust.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id(), 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pidfd_open retornou um descritor novo, agora de posse do File.
    Ok(unsafe { fs::File::from_raw_fd(fd as i32) })
}

/// `spawn` que repete algumas vezes quando o `execve` falha com `ETXTBSY`.
///
/// Acontece quando o executável acabou de ser gravado (atualização de pacote, ou o script falso
/// dos testes) e outra thread fez `fork` enquanto o arquivo ainda estava aberto para escrita: o
/// filho herda o descritor até o próprio `exec`. A janela é curta, então poucas tentativas com
/// espera crescente bastam; qualquer outro erro volta na hora.
pub(super) fn spawn_retrying(command: &mut Command) -> io::Result<Child> {
    let mut wait = Duration::from_millis(5);
    for _ in 0..6 {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                std::thread::sleep(wait);
                wait = wait.saturating_mul(2);
            }
            other => return other,
        }
    }
    command.spawn()
}

pub(super) fn wait_command(child: &mut Child, timeout: Duration) -> io::Result<ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    let fd = pidfd(child)?;
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "comando externo excedeu o prazo",
            ));
        }
        let millis = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: um pollfd válido; espera somente enquanto há comando pendente.
        let result = unsafe { libc::poll(&mut poll, 1, millis) };
        if result > 0 {
            return child.wait();
        }
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(io::Error::last_os_error());
        }
    }
}

pub(super) fn terminate(child: &mut Child) {
    // Só sinaliza o grupo se o filho ainda não foi recolhido: enquanto não houver
    // wait(), o pid (e o pgid, igual a ele por process_group(0)) não é reutilizado.
    if matches!(child.try_wait(), Ok(None)) {
        // SAFETY: grupo próprio do filho vivo/zumbi ainda não recolhido; não
        // sinaliza o grupo do daemon.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Conexão de sessão e assinatura de `NameOwnerChanged`, ambas com prazo.
fn startup_monitor(timeout: Duration) -> Option<(zbus::Connection, zbus::MessageStream)> {
    let setup = async {
        let connection = zbus::connection::Builder::session()
            .ok()?
            .method_timeout(TIMEOUT)
            .build()
            .await
            .ok()?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.DBus")
            .ok()?
            .interface("org.freedesktop.DBus")
            .ok()?
            .member("NameOwnerChanged")
            .ok()?
            .build();
        let stream = zbus::MessageStream::for_match_rule(rule, &connection, Some(64))
            .await
            .ok()?;
        Some((connection, stream))
    };
    let expired = async {
        async_io::Timer::after(timeout).await;
        None
    };
    future::block_on(future::or(setup, expired))
}

/// `Some(true)` se alguém possui `name` na sessão; `None` sem barramento ou no prazo.
pub(crate) fn name_has_owner(name: &str, timeout: Duration) -> Option<bool> {
    let query = async {
        let connection = zbus::connection::Builder::session()
            .ok()?
            .method_timeout(timeout)
            .build()
            .await
            .ok()?;
        let bus = zbus::fdo::DBusProxy::new(&connection).await.ok()?;
        bus.name_has_owner(name.try_into().ok()?).await.ok()
    };
    let expired = async {
        async_io::Timer::after(timeout).await;
        None
    };
    future::block_on(future::or(query, expired))
}

fn wait_startup(
    child: &mut Child,
    monitor: Option<(zbus::Connection, zbus::MessageStream)>,
    timeout: Duration,
) -> io::Result<()> {
    let fd = async_io::Async::new(pidfd(child)?)?;
    let pid = child.id();
    let ready = async {
        let Some((connection, mut stream)) = monitor else {
            return future::pending().await;
        };
        let bus = zbus::fdo::DBusProxy::new(&connection)
            .await
            .map_err(|_| io::Error::other("IPC do Handy indisponível"))?;
        while let Some(message) = stream.next().await {
            let message = message.map_err(|_| io::Error::other("IPC do Handy interrompida"))?;
            let Ok((name, _, owner)) = message.body().deserialize::<(String, String, String)>()
            else {
                continue;
            };
            if !name.ends_with(".SingleInstance") || owner.is_empty() {
                continue;
            }
            let Ok(name) = name.as_str().try_into() else {
                continue;
            };
            if bus
                .get_connection_unix_process_id(name)
                .await
                .is_ok_and(|owner_pid| owner_pid == pid)
            {
                return Ok(());
            }
        }
        Err(io::Error::other("IPC do Handy encerrada"))
    };
    let exited = async {
        fd.readable().await?;
        success(child.wait()?)
    };
    let expired = async {
        async_io::Timer::after(timeout).await;
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "inicialização do Handy excedeu o prazo",
        ))
    };
    future::block_on(future::or(ready, future::or(exited, expired)))
}

/// Recolhedor único de processos destacados: uma thread bloqueada em `poll(2)`
/// sobre um eventfd (novos filhos) e os pidfds dos filhos, sem prazo nem polling.
struct Reaper {
    pending: Mutex<Vec<(Child, &'static str)>>,
    wake: OwnedFd,
}

static REAPER: OnceLock<Option<Arc<Reaper>>> = OnceLock::new();

fn reaper() -> Option<&'static Arc<Reaper>> {
    REAPER
        .get_or_init(|| {
            // SAFETY: syscall sem ponteiros; o fd retornado passa a ser do OwnedFd.
            let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
            if fd < 0 {
                tracing::warn!(source = "reaper", "eventfd indisponível");
                return None;
            }
            // SAFETY: descritor novo e exclusivo.
            let wake = unsafe { OwnedFd::from_raw_fd(fd) };
            let reaper = Arc::new(Reaper {
                pending: Mutex::new(Vec::new()),
                wake,
            });
            let worker = Arc::clone(&reaper);
            std::thread::Builder::new()
                .name("toolbox-process-reaper".into())
                .spawn(move || reap_loop(&worker))
                .map_err(|error| {
                    tracing::warn!(source = "reaper", kind = ?error.kind(), "thread do recolhedor indisponível");
                })
                .ok()?;
            Some(reaper)
        })
        .as_ref()
}

fn reap_loop(reaper: &Reaper) {
    let mut children: Vec<(Child, fs::File, &'static str)> = Vec::new();
    loop {
        let mut fds = Vec::with_capacity(children.len() + 1);
        fds.push(libc::pollfd {
            fd: reaper.wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        fds.extend(children.iter().map(|(_, fd, _)| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }));
        // SAFETY: vetor de pollfd válido com o tamanho informado; espera sem prazo.
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if result < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            tracing::warn!(source = "reaper", "poll do recolhedor falhou");
            return;
        }
        // Filhos que terminaram (índices em ordem decrescente para remover).
        for index in (1..fds.len()).rev() {
            if fds[index].revents == 0 {
                continue;
            }
            let (mut child, _, source) = children.swap_remove(index - 1);
            report_exit(child.wait(), source);
        }
        if fds[0].revents != 0 {
            let mut counter = 0u64;
            // SAFETY: lê 8 bytes num u64 da pilha; eventfd não bloqueante.
            unsafe {
                libc::read(
                    reaper.wake.as_raw_fd(),
                    (&mut counter as *mut u64).cast(),
                    8,
                );
            }
            let new = match reaper.pending.lock() {
                Ok(mut pending) => std::mem::take(&mut *pending),
                Err(_) => return,
            };
            for (mut child, source) in new {
                match child.try_wait() {
                    Ok(Some(status)) => report_exit(Ok(status), source),
                    _ => match pidfd(&child) {
                        Ok(fd) => children.push((child, fd, source)),
                        // Sem pidfd o filho fica zumbi até o daemon sair; nunca é morto.
                        Err(_) => {
                            tracing::warn!(source, "pidfd indisponível; processo não recolhido")
                        }
                    },
                }
            }
        }
    }
}

fn report_exit(status: io::Result<ExitStatus>, source: &'static str) {
    match status {
        Ok(status) if status.success() => {}
        _ => tracing::warn!(source, "processo externo terminou sem sucesso"),
    }
}

/// Entrega o filho ao recolhedor único, sem criar uma thread por processo. Se o
/// recolhedor não existir, o filho segue vivo (vira zumbi ao sair, até o daemon
/// encerrar); nunca é morto por isso.
pub(super) fn detach(child: Child, source: &'static str) -> io::Result<()> {
    let Some(reaper) = reaper() else {
        tracing::warn!(
            source,
            "recolhedor indisponível; processo segue sem recolhimento"
        );
        drop(child);
        return Ok(());
    };
    reaper
        .pending
        .lock()
        .map_err(|_| io::Error::other("recolhedor indisponível"))?
        .push((child, source));
    let one = 1u64;
    // SAFETY: escreve 8 bytes de um u64 da pilha no eventfd do recolhedor.
    let written = unsafe { libc::write(reaper.wake.as_raw_fd(), (&one as *const u64).cast(), 8) };
    if written != 8 {
        // Só falha com o contador saturado; o recolhedor já foi acordado antes.
        tracing::debug!(source, "eventfd do recolhedor não aceitou escrita");
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    pub struct FakeHandy {
        pub dir: tempfile::TempDir,
        pub binary: PathBuf,
        pub log: PathBuf,
        pub proc_root: PathBuf,
    }

    impl FakeHandy {
        pub fn new(body: &str, running: bool) -> Self {
            let dir = tempfile::tempdir().expect("diretório isolado");
            let binary = dir.path().join("handy falso");
            let log = dir.path().join("argv.log");
            let proc_root = dir.path().join("proc");
            fs::create_dir(&proc_root).expect("proc falso");
            let fixture = Self {
                dir,
                binary,
                log,
                proc_root,
            };
            fixture.replace(body);
            if running {
                fixture.set_running(true);
            }
            fixture
        }

        /// Simula o Handy aberto (ou fechado) no /proc falso.
        pub fn set_running(&self, running: bool) {
            let process = self.proc_root.join("123");
            if running {
                fs::create_dir(&process).expect("processo falso");
                symlink(&self.binary, process.join("exe")).expect("executável falso");
            } else {
                fs::remove_dir_all(&process).expect("remover processo falso");
            }
        }

        pub fn replace(&self, body: &str) {
            // Caminhos do tempfile são controlados pelo teste; o argv não é
            // interpolado: o script registra separadamente cada argumento.
            let quoted_log = self.log.to_string_lossy().replace('\'', "'\\''");
            fs::write(
                &self.binary,
                format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{quoted_log}'\n{body}\n"),
            )
            .expect("script falso");
            fs::set_permissions(&self.binary, fs::Permissions::from_mode(0o700))
                .expect("executável");
        }

        pub fn controller(&self) -> Handy {
            let mut handy = Handy::new(self.binary.to_string_lossy().into_owned());
            handy.proc_root = self.proc_root.clone();
            handy.timeout = Duration::from_millis(200);
            handy.start_timeout = Duration::from_millis(400);
            handy.instance_name = None;
            handy
        }

        pub fn args(&self) -> Vec<String> {
            fs::read_to_string(&self.log)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    /// Espera (só no teste) até o pid sumir de /proc, ou seja, ser recolhido.
    pub fn wait_reaped(pid: u32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Path::new(&format!("/proc/{pid}")).exists() {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_support::{FakeHandy, wait_reaped};

    #[test]
    fn revisao_log_ausente_ou_sem_marcador_preserva_inicio_e_parada() {
        for log_exists in [false, true] {
            let fixture = FakeHandy::new("exit 0", true);
            let path = fixture.dir.path().join("status.log");
            if log_exists {
                fs::write(&path, "registro sintético sem marcador\n").unwrap();
            }
            let mut handy = fixture.controller();
            let observer = handy
                .toggle_with_log(DictationMode::PostProcess, Some(|| HandyLog::open(&path)))
                .unwrap();
            assert_eq!(observer.is_some(), log_exists);
            assert!(handy.is_recording());
            // A parada tem o mesmo flag e funciona enquanto o observador está armado.
            handy.toggle(DictationMode::Plain).unwrap();
            assert!(!handy.is_recording());
            assert_eq!(fixture.args(), ["--toggle-post-process"; 2]);
            if let Some(observer) = observer {
                assert!(
                    !observer
                        .wait_recording(Instant::now() + Duration::from_millis(20))
                        .unwrap()
                );
            }
        }
    }

    fn executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(path.parent().expect("pai")).expect("pasta");
        fs::write(path, "#!/bin/sh\nexit 0\n").expect("executável");
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("modo");
    }

    #[test]
    fn bare_name_is_found_anywhere_in_path() {
        let dir = tempfile::tempdir().expect("tmp");
        let first = dir.path().join("a");
        let second = dir.path().join("b");
        fs::create_dir_all(&first).expect("a");
        executable(&second.join("handy"));
        let path = std::env::join_paths([&first, &second]).expect("PATH");
        assert_eq!(
            resolve_binary_in("handy", Some(&path), None),
            Some(second.join("handy"))
        );
    }

    #[test]
    fn bare_name_falls_back_to_user_bin_when_path_misses_it() {
        let dir = tempfile::tempdir().expect("tmp");
        executable(&dir.path().join(".local/bin/handy"));
        let empty = dir.path().join("vazio");
        fs::create_dir_all(&empty).expect("vazio");
        assert_eq!(
            resolve_binary_in(
                "handy",
                Some(empty.as_os_str()),
                Some(dir.path().as_os_str())
            ),
            Some(dir.path().join(".local/bin/handy"))
        );
    }

    #[test]
    fn non_executable_or_missing_binary_is_not_resolved() {
        let dir = tempfile::tempdir().expect("tmp");
        // Nome que não existe nas pastas reservas do sistema (/usr/local/bin, /usr/bin).
        let name = "handy-teste-toolbox-sem-permissao";
        fs::write(dir.path().join(name), "").expect("arquivo");
        assert_eq!(
            resolve_binary_in(name, Some(dir.path().as_os_str()), None),
            None
        );
        let missing = dir.path().join("ausente");
        assert_eq!(
            resolve_binary_in(&missing.to_string_lossy(), None, None),
            None
        );
    }

    #[test]
    fn explicit_path_is_used_as_configured() {
        let dir = tempfile::tempdir().expect("tmp");
        let app = dir.path().join("Handy.AppImage");
        executable(&app);
        assert_eq!(
            resolve_binary_in(&app.to_string_lossy(), None, None),
            Some(app)
        );
    }

    #[test]
    fn default_name_is_kept_for_lookup_without_executing_it() {
        let handy = Handy::new("handy".into());
        assert_eq!(handy.binary, "handy");
        assert_eq!(handy.instance_name.as_deref(), Some(INSTANCE_NAME));
        assert_eq!(handy.start_timeout, Duration::from_secs(12));
        assert!(!handy.is_recording());
    }

    #[test]
    fn stop_uses_the_flag_that_started_recording() {
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        handy.toggle(DictationMode::Plain).expect("iniciar simples");
        assert!(handy.is_recording());
        // O modo pedido na parada é ignorado: para com o mesmo flag do início.
        handy
            .toggle(DictationMode::PostProcess)
            .expect("parar simples");
        assert!(!handy.is_recording());
        handy
            .toggle(DictationMode::PostProcess)
            .expect("iniciar processado");
        handy
            .toggle(DictationMode::Plain)
            .expect("parar processado");
        handy.toggle(DictationMode::Plain).expect("iniciar de novo");
        handy.cancel().expect("cancelar");
        assert!(!handy.is_recording());
        assert_eq!(
            fixture.args(),
            [
                "--toggle-transcription",
                "--toggle-transcription",
                "--toggle-post-process",
                "--toggle-post-process",
                "--toggle-transcription",
                "--cancel"
            ]
        );
    }

    #[test]
    fn toolbox_modes_always_record_with_toggle_transcription() {
        // D12: a reescrita é no hook; o Handy grava como no modo normal, sem o
        // pós-processamento dele.
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        for id in ["corrigido", "topicos", "meu-modo"] {
            let mode = DictationMode::parse(id).expect("modo");
            handy.toggle(mode).expect("iniciar");
            handy.toggle(DictationMode::PostProcess).expect("parar");
        }
        assert_eq!(fixture.args(), ["--toggle-transcription"; 6]);
    }

    #[test]
    fn stopping_when_handy_is_gone_never_starts_it() {
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        handy.toggle(DictationMode::Plain).expect("iniciar");
        fixture.set_running(false);
        handy.toggle(DictationMode::Plain).expect("parar sem Handy");
        assert!(!handy.is_recording());
        assert_eq!(fixture.args(), ["--toggle-transcription"]);
    }

    #[test]
    fn absent_binary_is_reported_without_starting_anything() {
        let fixture = FakeHandy::new("exit 0", false);
        let mut handy = Handy::new(
            fixture
                .dir
                .path()
                .join("ausente")
                .to_string_lossy()
                .into_owned(),
        );
        handy.instance_name = None;
        assert_eq!(
            handy
                .toggle(DictationMode::Plain)
                .expect_err("ausente")
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(!handy.is_recording());
        assert!(fixture.args().is_empty());
    }

    #[test]
    fn starts_hidden_before_toggle_when_not_running() {
        let fixture = FakeHandy::new("exit 0", false);
        let mut handy = fixture.controller();
        handy
            .toggle(DictationMode::Plain)
            .expect("iniciar e alternar");
        assert_eq!(fixture.args(), ["--start-hidden", "--toggle-transcription"]);
    }

    #[test]
    fn cancelling_stopped_handy_does_not_launch_it() {
        let fixture = FakeHandy::new("exit 0", false);
        let mut handy = fixture.controller();
        handy.cancel().expect("já está parado");
        assert!(!handy.is_recording());
        assert!(fixture.args().is_empty());
    }

    #[test]
    fn unknown_state_resyncs_with_cancel_before_refusing() {
        let fixture = FakeHandy::new("exit 7", true);
        let mut handy = fixture.controller();
        assert!(handy.toggle(DictationMode::Plain).is_err());
        assert!(!handy.is_recording());
        // Desconhecido + cancelamento falhando: recusa, sem outro toggle.
        assert!(handy.toggle(DictationMode::Plain).is_err());
        assert_eq!(fixture.args(), ["--toggle-transcription", "--cancel"]);
        // Desconhecido + cancelamento funcionando: ressincroniza e recusa este gesto.
        fixture.replace("exit 0");
        let refused = handy.toggle(DictationMode::Plain).expect_err("recusa");
        assert!(refused.to_string().contains("ressincronizado"));
        assert!(!handy.is_recording());
        // O próximo gesto já parte de "parado".
        handy
            .toggle(DictationMode::Plain)
            .expect("alternar depois de ressincronizar");
        assert!(handy.is_recording());
        assert_eq!(
            fixture.args(),
            [
                "--toggle-transcription",
                "--cancel",
                "--cancel",
                "--toggle-transcription"
            ]
        );
    }

    #[test]
    fn failed_stop_followed_by_cancel_leaves_handy_idle() {
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        handy.toggle(DictationMode::PostProcess).expect("iniciar");
        fixture.replace("[ \"$1\" = --cancel ] || exit 5");
        assert!(handy.toggle(DictationMode::Plain).is_err());
        // Contrato documentado: parada falhou → o chamador cancela.
        handy.cancel().expect("cancelar após parada falha");
        assert!(!handy.is_recording());
        handy
            .toggle(DictationMode::Plain)
            .expect_err("CLI ainda falha");
        assert_eq!(
            fixture.args(),
            [
                "--toggle-post-process",
                "--toggle-post-process",
                "--cancel",
                "--toggle-transcription"
            ]
        );
    }

    #[test]
    fn resync_sends_cancel_and_forces_idle_even_on_failure() {
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        handy.toggle(DictationMode::Plain).expect("iniciar");
        fixture.replace("exit 3");
        assert!(handy.resync().is_err());
        assert!(!handy.is_recording());
        fixture.replace("exit 0");
        // Zerado para "parado": o próximo toggle inicia, sem passar por --cancel.
        handy.toggle(DictationMode::PostProcess).expect("iniciar");
        assert_eq!(
            fixture.args(),
            [
                "--toggle-transcription",
                "--cancel",
                "--toggle-post-process"
            ]
        );
    }

    #[test]
    fn timeout_kills_and_reaps_command_and_keeps_state_unknown() {
        let fixture = FakeHandy::new("exec /usr/bin/sleep 10", true);
        let mut handy = fixture.controller();
        handy.timeout = Duration::from_millis(60);
        let start = Instant::now();
        assert_eq!(
            handy
                .toggle(DictationMode::Plain)
                .expect_err("prazo")
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(!handy.is_recording());
        // Desconhecido: tenta --cancel (que também expira) e recusa.
        assert!(handy.toggle(DictationMode::Plain).is_err());
        assert_eq!(fixture.args(), ["--toggle-transcription", "--cancel"]);
    }

    #[test]
    fn cancel_failure_does_not_claim_a_confirmed_idle_state() {
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        handy.toggle(DictationMode::Plain).expect("início falso");
        fixture.replace("exit 4");
        assert!(handy.cancel().is_err());
        assert!(!handy.is_recording());
        assert!(handy.toggle(DictationMode::Plain).is_err());
        assert_eq!(
            fixture.args(),
            ["--toggle-transcription", "--cancel", "--cancel"]
        );
    }

    #[test]
    fn failed_startup_never_sends_toggle() {
        let fixture = FakeHandy::new("exit 9", false);
        let mut handy = fixture.controller();
        assert!(handy.toggle(DictationMode::Plain).is_err());
        assert_eq!(fixture.args(), ["--start-hidden"]);
        assert!(!handy.is_recording());
    }

    #[test]
    fn startup_timeout_detaches_slow_handy_and_asks_to_retry() {
        let fixture = FakeHandy::new("", false);
        let pid_file = fixture.dir.path().join("pid");
        let quoted = pid_file.to_string_lossy().replace('\'', "'\\''");
        fixture.replace(&format!("echo $$ > '{quoted}'\nexec /usr/bin/sleep 10"));
        let mut handy = fixture.controller();
        handy.start_timeout = Duration::from_millis(80);
        let start = Instant::now();
        let error = handy
            .toggle(DictationMode::Plain)
            .expect_err("prazo de início");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("tente de novo"));
        assert!(start.elapsed() < Duration::from_secs(2));
        // Com a máquina carregada, o prazo de 80 ms pode vencer antes de o script falso gravar
        // os argumentos e o pid: espera os dois com prazo, em vez de ler uma vez só.
        let deadline = Instant::now() + Duration::from_secs(2);
        while fixture.args().is_empty() {
            assert!(
                Instant::now() < deadline,
                "Handy lento não gravou os argumentos"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fixture.args(), ["--start-hidden"]);
        while fs::read_to_string(&pid_file).map_or(true, |s| !s.ends_with('\n')) {
            assert!(Instant::now() < deadline, "Handy lento não gravou o pid");
            std::thread::sleep(Duration::from_millis(5));
        }
        let pid: i32 = fs::read_to_string(&pid_file)
            .expect("pid do Handy lento")
            .trim()
            .parse()
            .expect("pid");
        // Não foi morto: segue vivo, entregue ao recolhedor.
        assert!(Path::new(&format!("/proc/{pid}")).exists());
        // SAFETY: pid do processo de teste criado acima, ainda não recolhido.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        assert!(
            wait_reaped(pid as u32),
            "recolhedor não recolheu o Handy lento"
        );
    }

    #[test]
    fn deleted_executable_suffix_still_counts_as_running() {
        let fixture = FakeHandy::new("exit 0", false);
        let process = fixture.proc_root.join("456");
        fs::create_dir(&process).expect("processo falso");
        let canonical = fs::canonicalize(&fixture.binary).expect("canônico");
        std::os::unix::fs::symlink(
            format!("{} (deleted)", canonical.display()),
            process.join("exe"),
        )
        .expect("exe apagado");
        let mut handy = fixture.controller();
        handy.toggle(DictationMode::Plain).expect("já rodando");
        // Não tentou iniciar outra instância.
        assert_eq!(fixture.args(), ["--toggle-transcription"]);
        assert!(!same_executable(
            Path::new("/usr/bin/outro (deleted)"),
            Path::new("/usr/bin/handy")
        ));
    }

    #[test]
    fn detached_children_are_reaped_by_a_single_thread() {
        let threads = || {
            fs::read_dir("/proc/self/task")
                .expect("tasks")
                .filter_map(Result::ok)
                .filter(|task| {
                    fs::read_to_string(task.path().join("comm"))
                        .is_ok_and(|comm| comm.starts_with("toolbox-process"))
                })
                .count()
        };
        let mut pids = Vec::new();
        for _ in 0..5 {
            let child = quiet_command("/usr/bin/true").spawn().expect("true");
            pids.push(child.id());
            detach(child, "teste").expect("destacar");
        }
        for pid in pids {
            assert!(wait_reaped(pid), "filho {pid} ficou zumbi");
        }
        assert_eq!(threads(), 1);
    }

    #[test]
    fn terminate_after_wait_does_not_signal_a_reused_group() {
        let mut child = quiet_command("/usr/bin/true").spawn().expect("true");
        child.wait().expect("recolher");
        // Já recolhido: não pode chamar kill(-pid); só não deve falhar.
        terminate(&mut child);
    }

    #[test]
    fn calls_from_distinct_controllers_are_serialized() {
        let fixture = FakeHandy::new("exit 0", true);
        let quoted_log = fixture.log.to_string_lossy().replace('\'', "'\\''");
        fixture.replace(&format!(
            "/usr/bin/sleep 0.02\nprintf 'done\\n' >> '{quoted_log}'"
        ));
        let mut first = fixture.controller();
        let mut second = fixture.controller();
        let start = Arc::new(std::sync::Barrier::new(3));
        let a = Arc::clone(&start);
        let first = std::thread::spawn(move || {
            a.wait();
            first.toggle(DictationMode::Plain)
        });
        let b = Arc::clone(&start);
        let second = std::thread::spawn(move || {
            b.wait();
            second.toggle(DictationMode::PostProcess)
        });
        start.wait();
        first
            .join()
            .expect("primeira thread")
            .expect("primeiro CLI");
        second.join().expect("segunda thread").expect("segundo CLI");
        let args = fixture.args();
        assert_eq!(args.len(), 4);
        assert_eq!(args[1], "done");
        assert_eq!(args[3], "done");
        assert!(args.contains(&"--toggle-transcription".into()));
        assert!(args.contains(&"--toggle-post-process".into()));
    }

    #[test]
    fn voice_card_mark_idle_resyncs_recording_when_handy_finishes_on_its_own() {
        let fixture = FakeHandy::new("exit 0", true);
        let mut handy = fixture.controller();
        handy.toggle(DictationMode::Plain).expect("iniciar");
        assert!(handy.is_recording());
        handy.mark_idle();
        assert!(!handy.is_recording());
        // Próximo toggle volta a iniciar (e não parar).
        handy.toggle(DictationMode::Plain).expect("iniciar de novo");
        assert!(handy.is_recording());
    }
}
