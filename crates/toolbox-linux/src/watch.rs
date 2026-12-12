//! Recarga automática da configuração: observa o diretório do `config.toml` com
//! inotify e envia `Ctl(ReloadConfig)` quando o arquivo muda.
//!
//! - Observa o **diretório**, porque editores gravam num temporário e fazem
//!   `rename` por cima; filtra pelo nome do arquivo.
//! - Agrupa rajadas: um único prazo de 150 ms de silêncio, armado só enquanto há
//!   mudança pendente (limitado a 1 s desde a primeira, para escrita contínua).
//!   Sem mudança, a thread fica bloqueada em `poll(2)` sem prazo: nada de polling.
//! - Remover o arquivo não gera recarga (o daemon manteria a configuração atual);
//!   recriá-lo gera.
//! - Limite: se `config.toml` for um link simbólico, mudanças no alvo em outro
//!   diretório não são vistas; trocar o próprio link é.

use std::ffi::{CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use toolbox_core::{CtlCommand, DaemonEvent};

/// Silêncio exigido antes de avisar o daemon.
const QUIET: Duration = Duration::from_millis(150);
/// Prazo máximo desde a primeira mudança de uma rajada.
const MAX_DELAY: Duration = Duration::from_secs(1);
/// Mudanças no conteúdo ou na entrada do arquivo dentro do diretório.
const FILE_EVENTS: u32 =
    libc::IN_CLOSE_WRITE | libc::IN_MODIFY | libc::IN_MOVED_TO | libc::IN_CREATE;
/// O próprio diretório deixou de existir (ou foi movido): não há o que observar.
const DIR_GONE: u32 = libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED;

/// Observador do arquivo de configuração. O Drop encerra e recolhe a thread.
#[derive(Debug)]
pub struct ConfigWatcher {
    stop: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    /// Começa a observar `path` (o diretório precisa existir). Cada mudança,
    /// depois de agrupada, vira `DaemonEvent::Ctl(CtlCommand::ReloadConfig)`.
    pub fn spawn(path: &Path, tx: Sender<DaemonEvent>) -> io::Result<Self> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "caminho sem arquivo"))?
            .to_owned();
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        let inotify = inotify(dir)?;
        let stop = eventfd()?;
        // A thread usa o número do fd; o OwnedFd fica no ConfigWatcher e só é
        // fechado no Drop, depois do join.
        let stop_fd = stop.as_raw_fd();
        let thread = std::thread::Builder::new()
            .name("toolbox-config-watch".into())
            .spawn(move || watch_loop(&inotify, stop_fd, &name, &tx))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        let one = 1u64;
        // SAFETY: escreve 8 bytes de um u64 da pilha no eventfd vivo.
        unsafe {
            libc::write(self.stop.as_raw_fd(), (&one as *const u64).cast(), 8);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn eventfd() -> io::Result<OwnedFd> {
    // SAFETY: syscall sem ponteiros; o fd novo passa a ser do OwnedFd.
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: descritor novo e exclusivo.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn inotify(dir: &Path) -> io::Result<OwnedFd> {
    // SAFETY: syscall sem ponteiros; o fd novo passa a ser do OwnedFd.
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: descritor novo e exclusivo.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let dir = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "caminho com NUL"))?;
    let mask = FILE_EVENTS | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_ONLYDIR;
    // SAFETY: fd inotify vivo e string C válida durante a chamada.
    if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), dir.as_ptr(), mask) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

/// O que um lote de eventos do inotify significa para o arquivo observado.
#[derive(Debug, Default, PartialEq, Eq)]
struct Batch {
    changed: bool,
    dir_gone: bool,
}

/// Interpreta o buffer lido do inotify (`struct inotify_event` + nome).
fn parse_events(buf: &[u8], name: &OsStr) -> Batch {
    const HEADER: usize = std::mem::size_of::<libc::inotify_event>();
    let mut batch = Batch::default();
    let mut offset = 0;
    while offset + HEADER <= buf.len() {
        // SAFETY: há HEADER bytes a partir de offset; leitura sem alinhamento.
        let event: libc::inotify_event =
            unsafe { std::ptr::read_unaligned(buf[offset..].as_ptr().cast()) };
        let start = offset + HEADER;
        let end = (start + event.len as usize).min(buf.len());
        offset = start + event.len as usize;
        if event.mask & libc::IN_Q_OVERFLOW != 0 {
            // Eventos perdidos: na dúvida, recarrega.
            batch.changed = true;
            continue;
        }
        if event.mask & DIR_GONE != 0 {
            batch.dir_gone = true;
            continue;
        }
        if event.mask & libc::IN_ISDIR != 0 || event.mask & FILE_EVENTS == 0 {
            continue;
        }
        // O nome vem preenchido com NULs até um tamanho alinhado.
        let raw = &buf[start..end];
        let raw = &raw[..raw.iter().position(|b| *b == 0).unwrap_or(raw.len())];
        if OsStr::from_bytes(raw) == name {
            batch.changed = true;
        }
    }
    batch
}

/// Prazo do agrupamento: silêncio de `QUIET`, nunca além de `MAX_DELAY` da 1ª mudança.
#[derive(Debug, Default)]
struct Debounce {
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Debounce {
    fn change(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    fn deadline(&self) -> Option<Instant> {
        Some((self.last? + QUIET).min(self.first? + MAX_DELAY))
    }

    /// `true` se o prazo venceu; zera o estado.
    fn due(&mut self, now: Instant) -> bool {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            *self = Self::default();
            true
        } else {
            false
        }
    }
}

fn watch_loop(inotify: &OwnedFd, stop: libc::c_int, name: &OsStr, tx: &Sender<DaemonEvent>) {
    let mut debounce = Debounce::default();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let timeout = match debounce.deadline() {
            None => -1,
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .saturating_add(1)
                .min(i32::MAX as u128) as i32,
        };
        let mut fds = [
            libc::pollfd {
                fd: inotify.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stop,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: dois pollfd válidos; prazo só com mudança pendente.
        let result = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
        if result < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            send_error(tx, "falha ao observar a configuração");
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        if fds[0].revents != 0 {
            // SAFETY: buffer próprio com o tamanho informado; fd não bloqueante.
            let read =
                unsafe { libc::read(inotify.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if read > 0 {
                let batch = parse_events(&buf[..read as usize], name);
                if batch.changed {
                    debounce.change(Instant::now());
                }
                if batch.dir_gone {
                    send_error(
                        tx,
                        "diretório da configuração removido; recarga automática parada",
                    );
                    return;
                }
            } else if read < 0
                && !matches!(
                    io::Error::last_os_error().kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                )
            {
                send_error(tx, "falha ao ler eventos da configuração");
                return;
            }
        }
        if debounce.due(Instant::now())
            && tx.send(DaemonEvent::Ctl(CtlCommand::ReloadConfig)).is_err()
        {
            // O daemon encerrou o canal: nada mais a avisar.
            return;
        }
    }
}

fn send_error(tx: &Sender<DaemonEvent>, message: &'static str) {
    tracing::warn!(source = "watch", message);
    let _ = tx.send(DaemonEvent::IntegrationError {
        source: "watch",
        message: message.into(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc::{Receiver, channel};

    fn reloads_within(rx: &Receiver<DaemonEvent>, window: Duration) -> usize {
        let deadline = Instant::now() + window;
        let mut count = 0;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(DaemonEvent::Ctl(CtlCommand::ReloadConfig)) => count += 1,
                Ok(other) => panic!("evento inesperado: {other:?}"),
                Err(_) => break,
            }
        }
        count
    }

    fn setup() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        ConfigWatcher,
        Receiver<DaemonEvent>,
    ) {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, "# inicial\n").expect("inicial");
        let (tx, rx) = channel();
        let watcher = ConfigWatcher::spawn(&path, tx).expect("observar");
        (dir, path, watcher, rx)
    }

    #[test]
    fn direct_write_sends_one_reload() {
        let (_dir, path, _watcher, rx) = setup();
        fs::write(&path, "[input]\nlong_press_ms = 300\n").expect("escrever");
        assert_eq!(reloads_within(&rx, Duration::from_millis(600)), 1);
    }

    #[test]
    fn atomic_rename_sends_one_reload() {
        let (dir, path, _watcher, rx) = setup();
        let temp = dir.path().join(".config.toml.swp");
        fs::write(&temp, "[input]\n").expect("temporário");
        fs::rename(&temp, &path).expect("rename");
        assert_eq!(reloads_within(&rx, Duration::from_millis(600)), 1);
    }

    #[test]
    fn burst_of_writes_is_grouped_into_one_reload() {
        let (_dir, path, _watcher, rx) = setup();
        for i in 0..20 {
            fs::write(&path, format!("# versão {i}\n")).expect("escrever");
        }
        assert_eq!(reloads_within(&rx, Duration::from_millis(600)), 1);
    }

    #[test]
    fn other_files_and_deletion_are_ignored() {
        let (dir, path, _watcher, rx) = setup();
        fs::write(dir.path().join("outro.toml"), "x").expect("outro");
        fs::write(dir.path().join("config.toml.bak"), "x").expect("backup");
        fs::create_dir(dir.path().join("config.toml.d")).expect("subdir");
        fs::remove_file(&path).expect("remover");
        assert_eq!(reloads_within(&rx, Duration::from_millis(400)), 0);
        // Recriar o arquivo volta a avisar.
        fs::write(&path, "# de volta\n").expect("recriar");
        assert_eq!(reloads_within(&rx, Duration::from_millis(600)), 1);
    }

    #[test]
    fn separate_changes_send_separate_reloads() {
        let (_dir, path, _watcher, rx) = setup();
        fs::write(&path, "# 1\n").expect("1");
        assert_eq!(reloads_within(&rx, Duration::from_millis(500)), 1);
        fs::write(&path, "# 2\n").expect("2");
        assert_eq!(reloads_within(&rx, Duration::from_millis(500)), 1);
    }

    #[test]
    fn drop_stops_the_thread_promptly() {
        let (_dir, _path, watcher, _rx) = setup();
        let started = Instant::now();
        drop(watcher);
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn removed_directory_is_reported_and_stops() {
        let dir = tempfile::tempdir().expect("dir");
        let sub = dir.path().join("toolbox");
        fs::create_dir(&sub).expect("subdir");
        let (tx, rx) = channel();
        let _watcher = ConfigWatcher::spawn(&sub.join("config.toml"), tx).expect("observar");
        fs::remove_dir(&sub).expect("remover diretório");
        match rx.recv_timeout(Duration::from_secs(1)).expect("aviso") {
            DaemonEvent::IntegrationError { source, .. } => assert_eq!(source, "watch"),
            other => panic!("evento inesperado: {other:?}"),
        }
    }

    #[test]
    fn missing_directory_is_an_error() {
        let dir = tempfile::tempdir().expect("dir");
        let (tx, _rx) = channel();
        let error = ConfigWatcher::spawn(&dir.path().join("nao/existe/config.toml"), tx)
            .expect_err("sem diretório");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn debounce_waits_for_quiet_but_caps_the_delay() {
        let t0 = Instant::now();
        let mut debounce = Debounce::default();
        assert_eq!(debounce.deadline(), None);
        debounce.change(t0);
        assert_eq!(debounce.deadline(), Some(t0 + QUIET));
        assert!(!debounce.due(t0 + QUIET - Duration::from_millis(1)));
        // Mudanças contínuas empurram o prazo, mas nunca além de MAX_DELAY.
        for step in 1..=20 {
            debounce.change(t0 + Duration::from_millis(100 * step));
        }
        assert_eq!(debounce.deadline(), Some(t0 + MAX_DELAY));
        assert!(debounce.due(t0 + MAX_DELAY));
        assert_eq!(debounce.deadline(), None);
    }

    #[test]
    fn parser_filters_by_exact_name() {
        fn event(mask: u32, name: &str) -> Vec<u8> {
            let mut padded = name.as_bytes().to_vec();
            padded.resize(name.len().div_ceil(16) * 16 + 16, 0);
            let header = libc::inotify_event {
                wd: 1,
                mask,
                cookie: 0,
                len: padded.len() as u32,
            };
            // SAFETY: struct POD copiada byte a byte para o vetor.
            let mut bytes = unsafe {
                std::slice::from_raw_parts(
                    (&header as *const libc::inotify_event).cast::<u8>(),
                    std::mem::size_of::<libc::inotify_event>(),
                )
            }
            .to_vec();
            bytes.extend(padded);
            bytes
        }
        let name = OsStr::new("config.toml");
        let mut buf = event(libc::IN_CLOSE_WRITE, "config.toml.bak");
        buf.extend(event(libc::IN_CREATE | libc::IN_ISDIR, "config.toml"));
        assert_eq!(parse_events(&buf, name), Batch::default());
        buf.extend(event(libc::IN_MOVED_TO, "config.toml"));
        assert!(parse_events(&buf, name).changed);
        assert!(parse_events(&event(libc::IN_DELETE_SELF, ""), name).dir_gone);
        assert!(parse_events(&event(libc::IN_Q_OVERFLOW, ""), name).changed);
    }
}
