//! Cópia do Resultado. No Wayland, o que uma janela copia morre com ela; por isso o texto
//! vai ao daemon pela IPC local (`studio-copy <n>\n` + n bytes) e ele mantém a oferta.
//! Sem daemon, a própria janela copia e avisa que fechar perderia o texto.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// Maior texto que o daemon aceita (o mesmo limite do monitor de clipboard: 2 MiB).
pub const MAX_COPY: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyError {
    /// O daemon não está rodando ou não respondeu.
    NoDaemon,
    /// Texto maior que [`MAX_COPY`].
    TooLarge,
    /// O daemon respondeu com erro.
    Refused(String),
}

/// Quem põe o texto no clipboard.
pub trait Copier {
    fn copy(&self, text: &str) -> Result<(), CopyError>;
}

/// Cópia pelo daemon (`$XDG_RUNTIME_DIR/toolbox.sock`, 0600).
#[derive(Debug, Clone)]
pub struct DaemonCopier {
    pub socket: Option<PathBuf>,
}

impl DaemonCopier {
    pub fn from_env() -> Self {
        let socket = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("toolbox.sock"));
        DaemonCopier { socket }
    }
}

impl Copier for DaemonCopier {
    fn copy(&self, text: &str) -> Result<(), CopyError> {
        if text.len() > MAX_COPY {
            return Err(CopyError::TooLarge);
        }
        let path = self.socket.as_ref().ok_or(CopyError::NoDaemon)?;
        send(path, text).map_err(|e| match e {
            SendError::Io => CopyError::NoDaemon,
            SendError::Refused(msg) => CopyError::Refused(msg),
        })
    }
}

enum SendError {
    /// Conexão, escrita ou leitura falhou (o motivo não importa: vale como sem daemon).
    Io,
    Refused(String),
}

impl From<io::Error> for SendError {
    fn from(_: io::Error) -> Self {
        SendError::Io
    }
}

fn send(path: &PathBuf, text: &str) -> Result<(), SendError> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_write_timeout(Some(Duration::from_millis(1500)))?;
    stream.set_read_timeout(Some(Duration::from_millis(1500)))?;
    stream.write_all(format!("studio-copy {}\n", text.len()).as_bytes())?;
    stream.write_all(text.as_bytes())?;
    stream.flush()?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    let reply = reply.trim();
    if reply == "ok" {
        Ok(())
    } else {
        Err(SendError::Refused(
            reply.strip_prefix("erro: ").unwrap_or(reply).to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixListener;

    #[test]
    fn copy_falls_back_to_local_when_daemon_missing() {
        let dir = std::env::temp_dir().join(format!("studio-copy-{}", std::process::id()));
        let missing = DaemonCopier {
            socket: Some(dir.join("ausente.sock")),
        };
        assert_eq!(missing.copy("oi"), Err(CopyError::NoDaemon));
        assert_eq!(
            DaemonCopier { socket: None }.copy("oi"),
            Err(CopyError::NoDaemon)
        );
        let big = "a".repeat(MAX_COPY + 1);
        assert_eq!(missing.copy(&big), Err(CopyError::TooLarge));
    }

    #[test]
    fn copy_speaks_the_protocol() {
        let dir = std::env::temp_dir().join(format!("studio-copy-ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("t.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut header = Vec::new();
            let mut byte = [0u8];
            while s.read(&mut byte).unwrap() == 1 && byte[0] != b'\n' {
                header.push(byte[0]);
            }
            let n: usize = String::from_utf8(header)
                .unwrap()
                .strip_prefix("studio-copy ")
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0u8; n];
            s.read_exact(&mut body).unwrap();
            s.write_all(b"ok\n").unwrap();
            String::from_utf8(body).unwrap()
        });
        let copier = DaemonCopier {
            socket: Some(sock.clone()),
        };
        assert_eq!(copier.copy("Maçã\n"), Ok(()));
        assert_eq!(server.join().unwrap(), "Maçã\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
