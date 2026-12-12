//! No Handy 0.10.2, a confirmação do microfone e da colagem sai em DEBUG no log
//! local. Observamos só os marcadores de estado novos, sem consultar ajustes, abrir
//! o microfone ou repassar linhas do Handy. Sem marcador válido, a confirmação fica pendente.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::sys::{DirWatch, poll};

const LOG_ACTIONS: &str = "[handy_app_lib::actions][DEBUG] ";
const LOG_CLIPBOARD: &str = "[handy_app_lib::clipboard][INFO] ";
const READY: &str = "Microphone is receiving samples; recording is ready";
const PASTED: &str = "Text pasted successfully in ";
const PASTE_METHOD: &str = "Using paste method: ";
const MAX_LOG_BATCH: u64 = 1024 * 1024;

/// Leitor posicionado no fim do log, armado antes do comando que deve produzir o evento.
#[derive(Debug)]
pub struct HandyLog {
    file: File,
    watch: DirWatch,
}

impl HandyLog {
    pub fn open_default() -> io::Result<Self> {
        let home = |key| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let data = home("XDG_DATA_HOME")
            .or_else(|| home("HOME").map(|path| path.join(".local/share")))
            .ok_or(io::ErrorKind::NotFound)?;
        Self::open(&data.join("com.pais.handy/logs/handy.log"))
    }

    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let watch =
            DirWatch::with_mask(path, libc::IN_MODIFY | libc::IN_ATTRIB | libc::IN_MOVE_SELF)?;
        file.seek(SeekFrom::End(0))?;
        Ok(Self { file, watch })
    }

    pub fn wait_recording(self, deadline: Instant) -> io::Result<bool> {
        self.wait(deadline, |line| {
            (message(line, LOG_ACTIONS) == Some(READY)).then_some(true)
        })
    }

    pub fn wait_pasted(self, deadline: Instant) -> io::Result<bool> {
        let mut clipboard_paste = false;
        self.wait(deadline, |line| {
            if let Some((method, _)) = message(line, LOG_CLIPBOARD)
                .and_then(|text| text.strip_prefix(PASTE_METHOD)?.split_once(','))
            {
                // Direct digita o texto e um Ctrl+Z pode desfazer apenas a última parte.
                clipboard_paste = matches!(method, "CtrlV" | "CtrlShiftV" | "ShiftInsert");
            }
            message(line, LOG_ACTIONS)
                .is_some_and(|text| text.starts_with(PASTED))
                .then_some(clipboard_paste)
        })
    }

    fn wait(
        mut self,
        deadline: Instant,
        mut event: impl FnMut(&str) -> Option<bool>,
    ) -> io::Result<bool> {
        let mut pending = Vec::new();
        loop {
            if Instant::now() >= deadline {
                return Ok(false);
            }
            // Em unlink, IN_DELETE_SELF fica pendente até o fd fechar. IN_ATTRIB acorda
            // o laço, e o inode aberto revela a remoção ou truncamento.
            let changed_file = self.watch.take_events().into_iter().any(|(mask, _)| {
                mask & (libc::IN_MOVE_SELF | libc::IN_IGNORED | libc::IN_Q_OVERFLOW) != 0
            });
            let metadata = self.file.metadata()?;
            if changed_file
                || metadata.nlink() == 0
                || metadata.len() < self.file.stream_position()?
            {
                return Ok(false);
            }
            (&mut self.file)
                .take(MAX_LOG_BATCH)
                .read_to_end(&mut pending)?;
            if pending.len() as u64 >= MAX_LOG_BATCH {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if let Some(last_newline) = pending.iter().rposition(|&byte| byte == b'\n') {
                for line in pending[..last_newline].split(|&byte| byte == b'\n') {
                    if let Ok(line) = std::str::from_utf8(line)
                        && let Some(confirmed) = event(line)
                    {
                        return Ok(confirmed);
                    }
                }
                pending.drain(..=last_newline);
            }
            let mut fds = [libc::pollfd {
                fd: self.watch.fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            poll(
                &mut fds,
                Some(deadline.saturating_duration_since(Instant::now())),
            )?;
        }
    }
}

/// O formato é `[data][hora][módulo][nível] mensagem`. Só aceita módulos fixos.
fn message<'a>(line: &'a str, source: &str) -> Option<&'a str> {
    let (_, rest) = line.strip_prefix('[')?.split_once("][")?;
    let (_, rest) = rest.split_once(']')?;
    rest.strip_prefix(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    #[test]
    fn prontidao_ignora_registro_antigo_e_espera_novas_amostras() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let ready = format!("[2026-12-08][12:00:00]{LOG_ACTIONS}{READY}");
        writeln!(file, "{ready}").unwrap();
        assert!(
            !HandyLog::open(file.path())
                .unwrap()
                .wait_recording(Instant::now() + Duration::from_millis(20))
                .unwrap()
        );
        let log = HandyLog::open(file.path()).unwrap();
        let mut append = file.reopen().unwrap();
        append.seek(SeekFrom::End(0)).unwrap();
        let writer = std::thread::spawn(move || writeln!(append, "{ready}").unwrap());
        assert!(
            log.wait_recording(Instant::now() + Duration::from_secs(2))
                .unwrap()
        );
        writer.join().unwrap();
    }

    #[test]
    fn revisao_descarta_observacao_de_log_truncado_ou_rotacionado() {
        for change in ["truncar", "renomear", "remover"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("status.log");
            std::fs::write(&path, "registro sintético anterior\n").unwrap();
            let log = HandyLog::open(&path).unwrap();
            match change {
                "truncar" => std::fs::write(&path, "").unwrap(),
                "renomear" => std::fs::rename(&path, dir.path().join("anterior.log")).unwrap(),
                _ => std::fs::remove_file(&path).unwrap(),
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            assert!(!log.wait_recording(deadline).unwrap());
            assert!(
                Instant::now() < deadline,
                "a invalidação do arquivo deve encerrar a espera"
            );
        }
    }

    #[test]
    fn so_modo_que_cola_libera_confirmacao_da_colagem() {
        for method in ["ShiftInsert", "None", "Direct"] {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            let log = HandyLog::open(file.path()).unwrap();
            writeln!(file, "[2026-12-08][12:00:00]{LOG_CLIPBOARD}{PASTE_METHOD}{method}, delay before: 10ms, delay after: 30ms").unwrap();
            writeln!(file, "[2026-12-08][12:00:00]{LOG_ACTIONS}{PASTED}40ms").unwrap();
            let pasted = log.wait_pasted(Instant::now() + Duration::from_secs(1));
            assert_eq!(pasted.unwrap(), method == "ShiftInsert");
        }
    }
}
