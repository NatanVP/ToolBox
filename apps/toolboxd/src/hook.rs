//! Hook de transcrição do Handy (`docs/research/11-modos-de-ditado.md` §3.1 itens 3–4, §3.4).
//!
//! O Handy executa `~/.local/share/com.pais.handy/hooks/transcription` sem argumentos depois de
//! cada ditado: o texto chega no stdin e o que o hook escrever no stdout é colado. Esse caminho é
//! um link simbólico para o `toolboxd`, que reconhece o modo pelo `argv[0]`
//! ([`is_hook_invocation`]) e repassa o texto ao daemon por um socket próprio.
//!
//! ```text
//! Handy ──stdin──► toolboxd (modo hook) ──HOOK1──► toolbox-hook.sock ──► HookHandler
//!       ◄─stdout──                       ◄──OK────
//! ```
//!
//! **Regra de ouro:** em qualquer falha (daemon ausente, prazo, resposta inválida, texto grande
//! demais ou fora do UTF-8), o modo hook devolve o texto original intacto e sai com 0. O ditado
//! nunca se perde por causa do ToolBox.
//!
//! Protocolo (socket Unix `$XDG_RUNTIME_DIR/toolbox-hook.sock`, 0600, separado do socket de
//! controle, cujas linhas são de 64 bytes com prazo de 1 s):
//!
//! ```text
//! cliente → HOOK1 <len>\n<len bytes UTF-8>
//! daemon  → OK <len>\n<len bytes UTF-8>      (len 0 = não colar nada)
//!         | ERR <motivo>\n                   (o cliente devolve o original)
//! ```
//!
//! O cliente espera no máximo [`HOOK_DEADLINE`] (menos que os 30 s do Handy). O daemon atende
//! cada pedido numa thread própria (no máximo [`MAX_IN_FLIGHT`] ao mesmo tempo) e entrega o
//! texto a um [`HookHandler`]: no daemon, `dictation::Dictation` (fila de sessões e reescrita
//! por IA).
//!
//! Logs: nunca o texto. Só tamanhos e o desfecho.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Maior texto aceito do Handy; acima disso o hook devolve o original sem falar com o daemon.
pub const MAX_TEXT: usize = 64 * 1024;
/// Maior resposta aceita do daemon (a reescrita pode crescer um pouco).
pub const MAX_REPLY: usize = 4 * MAX_TEXT;
/// Espera total do modo hook pelo daemon: menos que os 30 s após os quais o Handy desiste.
pub const HOOK_DEADLINE: Duration = Duration::from_secs(25);
/// Espera pelo daemon com texto vazio (só consome a sessão; nada a colar).
const EMPTY_DEADLINE: Duration = Duration::from_secs(2);
/// Prazo para o pedido chegar inteiro ao daemon (o cliente o envia de uma vez).
const REQUEST_READ_DEADLINE: Duration = Duration::from_secs(2);
/// Margem entre o prazo dado ao [`HookHandler`] e o do cliente, para a resposta ainda chegar.
const REPLY_MARGIN: Duration = Duration::from_secs(1);
/// Pedidos atendidos ao mesmo tempo; o pipeline do Handy é sequencial, então 4 já é folga.
pub const MAX_IN_FLIGHT: usize = 4;
/// Maior cabeçalho (`HOOK1 <len>` ou `OK <len>`), sem o `\n`.
const MAX_HEADER: usize = 32;

/// Nome do socket do hook em `$XDG_RUNTIME_DIR`.
pub const SOCKET_NAME: &str = "toolbox-hook.sock";

/// Marcador vazio (0600) ao lado do socket indicando que a transcrição em curso pertence a uma
/// janela do ToolBox: em falha de transporte no socket, o hook devolve saída vazia em vez de
/// cair no fallback e colar a instrução falada. Nunca guarda texto do usuário.
pub fn window_marker_path(socket: &Path) -> PathBuf {
    let mut name = socket.as_os_str().to_os_string();
    name.push(".window");
    PathBuf::from(name)
}

fn consume_window_marker(socket: Option<&Path>) -> bool {
    socket.is_some_and(|path| fs::remove_file(window_marker_path(path)).is_ok())
}

// ======================================================================= modo hook (cliente)

/// O processo foi iniciado como o hook do Handy (`argv[0]` termina em `hooks/transcription`)?
pub fn is_hook_invocation(argv0: &OsStr) -> bool {
    Path::new(argv0).ends_with("hooks/transcription")
}

/// Como terminou o modo hook (só para o aviso em stderr; a saída é sempre 0).
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// O daemon respondeu e a resposta foi escrita.
    Daemon,
    /// Texto vazio: nada a colar (o daemon é avisado, para consumir a sessão).
    Empty,
    /// Falha de transporte durante um ditado destinado a janela do ToolBox: saída mantida vazia
    /// para não colar a instrução/pergunta falada no app em foco.
    WindowSuppressed(String),
    /// Original devolvido; o motivo é curto e nunca contém o texto.
    Original(String),
}

/// Modo hook: lê o texto de `input` até o EOF, pede ao daemon em `socket` e escreve o resultado
/// em `output`. Em qualquer falha, escreve o texto original. Erros de escrita em `output` não
/// têm a quem ser entregues: são só reportados no [`Outcome`].
pub fn run_hook(
    mut input: impl Read,
    mut output: impl Write,
    socket: Option<&Path>,
    deadline: Duration,
) -> Outcome {
    let started = Instant::now();
    let mut text = Vec::with_capacity(4096);
    let read = (&mut input)
        .take(MAX_TEXT as u64 + 1)
        .read_to_end(&mut text);
    if let Err(e) = read {
        let _ = output.write_all(&text);
        return Outcome::Original(format!("stdin: {}", e.kind()));
    }
    if text.len() > MAX_TEXT {
        let why = format!("texto acima de {MAX_TEXT} bytes");
        if consume_window_marker(socket) {
            let _ = io::copy(&mut input, &mut io::sink());
            return Outcome::WindowSuppressed(why);
        }
        // Grande demais: devolve tudo, inclusive o que ainda não foi lido, sem mexer.
        let copied = output
            .write_all(&text)
            .and_then(|()| io::copy(&mut input, &mut output).map(drop));
        return Outcome::Original(match copied {
            Ok(()) => why,
            Err(e) => format!("{why}; cópia: {}", e.kind()),
        });
    }
    if text.is_empty() {
        // Avisa o daemon (`HOOK1 0`) para a sessão deste ditado não sobrar e casar com o texto
        // do próximo. A resposta não importa: não há nada a colar.
        if let Some(socket) = socket {
            let _ = ask_daemon(socket, &text, started + deadline.min(EMPTY_DEADLINE));
        }
        return Outcome::Empty;
    }
    let reply = match (std::str::from_utf8(&text), socket) {
        (Err(_), _) => Err("texto não é UTF-8".to_owned()),
        (Ok(_), None) => Err("XDG_RUNTIME_DIR não definido".to_owned()),
        (Ok(_), Some(socket)) => ask_daemon(socket, &text, started + deadline),
    };
    match reply {
        Ok(reply) => match output.write_all(&reply).and_then(|()| output.flush()) {
            Ok(()) => Outcome::Daemon,
            Err(e) => Outcome::Original(format!("stdout: {}", e.kind())),
        },
        Err(why) => {
            if consume_window_marker(socket) {
                return Outcome::WindowSuppressed(why);
            }
            let _ = output.write_all(&text).and_then(|()| output.flush());
            Outcome::Original(why)
        }
    }
}

/// Um pedido ao daemon, com prazo absoluto. `Err` traz um motivo curto, sem o texto.
fn ask_daemon(socket: &Path, text: &[u8], deadline: Instant) -> Result<Vec<u8>, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| format!("daemon: {}", e.kind()))?;
    let io_err = |e: io::Error| match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "prazo esgotado".to_owned(),
        k => format!("socket: {k}"),
    };
    stream
        .set_write_timeout(Some(left(deadline)?))
        .map_err(io_err)?;
    let mut request = format!("HOOK1 {}\n", text.len()).into_bytes();
    request.extend_from_slice(text);
    stream.write_all(&request).map_err(io_err)?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let header = read_header(&mut stream, deadline).map_err(io_err)?;
    let len = match header.split_once(' ') {
        Some(("OK", n)) => n
            .parse::<usize>()
            .map_err(|_| "resposta inválida".to_owned())?,
        Some(("ERR", _)) => return Err("daemon recusou".to_owned()),
        _ => return Err("resposta inválida".to_owned()),
    };
    if len > MAX_REPLY {
        return Err("resposta grande demais".to_owned());
    }
    let body = read_exact_by(&mut stream, len, deadline).map_err(io_err)?;
    if std::str::from_utf8(&body).is_err() {
        return Err("resposta não é UTF-8".to_owned());
    }
    Ok(body)
}

fn left(deadline: Instant) -> Result<Duration, String> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err("prazo esgotado".to_owned())
    } else {
        Ok(left)
    }
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "prazo esgotado")
}

/// Lê um byte por vez até o `\n` (no máximo [`MAX_HEADER`]), sem passar do prazo.
fn read_header(stream: &mut UnixStream, deadline: Instant) -> io::Result<String> {
    let mut line = Vec::with_capacity(MAX_HEADER);
    let mut byte = [0u8; 1];
    loop {
        let wait = left(deadline).map_err(|_| timed_out())?;
        stream.set_read_timeout(Some(wait))?;
        match stream.read(&mut byte) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) if line.len() >= MAX_HEADER => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "cabeçalho longo",
                ));
            }
            Ok(_) => line.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    String::from_utf8(line).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "cabeçalho"))
}

/// Lê exatamente `len` bytes até `deadline`, mesmo com um remetente lento.
fn read_exact_by(stream: &mut UnixStream, len: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut filled = 0;
    while filled < len {
        let wait = left(deadline).map_err(|_| timed_out())?;
        stream.set_read_timeout(Some(wait))?;
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(buf)
}

// ==================================================================== servidor (daemon)

/// Trabalho que só começa depois do envio da resposta.
pub type AfterReply = Box<dyn FnOnce() + Send>;

/// Ponto de extensão do daemon: o que fazer com o texto de um ditado.
pub trait HookHandler: Send + Sync + 'static {
    /// Devolve o texto a colar (vazio = o Handy não cola nada). Deve terminar antes de
    /// `deadline`; depois dele o hook já devolveu o original e a resposta é descartada. Erros
    /// internos viram o próprio `text`.
    fn transcription(&self, text: &str, deadline: Instant) -> String;

    fn reply(&self, text: &str, deadline: Instant) -> (String, Option<AfterReply>) {
        (self.transcription(text, deadline), None)
    }
}

/// Devolve o texto intacto (testes do protocolo).
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Identity;

#[cfg(test)]
impl HookHandler for Identity {
    fn transcription(&self, text: &str, _deadline: Instant) -> String {
        text.to_owned()
    }
}

/// Socket do hook em escuta; apaga o arquivo no `Drop`. Só o daemon que já é dono de
/// `toolbox.lock` (ver `ipc::Server`) o cria, então um socket velho no caminho pode ser apagado.
#[derive(Debug)]
pub struct HookServer {
    path: PathBuf,
    listener: Option<UnixListener>,
}

impl HookServer {
    pub fn bind(path: &Path) -> io::Result<HookServer> {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let _ = fs::remove_file(window_marker_path(path));
        let listener = UnixListener::bind(path)?;
        // `$XDG_RUNTIME_DIR` já é 0700; o 0600 é a segunda camada (como em `ipc::Server`).
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(HookServer {
            path: path.to_owned(),
            listener: Some(listener),
        })
    }

    /// Atende numa thread própria (bloqueada em `accept`, sem polling); cada pedido ganha uma
    /// thread, até [`MAX_IN_FLIGHT`] ao mesmo tempo.
    pub fn spawn(&mut self, handler: Arc<dyn HookHandler>) -> io::Result<JoinHandle<()>> {
        self.spawn_with(handler, HOOK_DEADLINE)
    }

    fn spawn_with(
        &mut self,
        handler: Arc<dyn HookHandler>,
        hook_deadline: Duration,
    ) -> io::Result<JoinHandle<()>> {
        let listener = self
            .listener
            .take()
            .ok_or_else(|| io::Error::other("servidor do hook já iniciado"))?;
        let in_flight = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new()
            .name("toolbox-hook".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    match conn {
                        Ok(stream) => dispatch(stream, &handler, &in_flight, hook_deadline),
                        Err(e) => tracing::warn!(error = %e, "accept no socket do hook"),
                    }
                }
            })
    }
}

impl Drop for HookServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        // O marcador de destino de janela não sobrevive ao daemon.
        let _ = fs::remove_file(window_marker_path(&self.path));
    }
}

/// Libera a vaga de pedido quando a thread termina, mesmo em pânico.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn dispatch(
    mut stream: UnixStream,
    handler: &Arc<dyn HookHandler>,
    in_flight: &Arc<AtomicUsize>,
    hook_deadline: Duration,
) {
    let accepted = Instant::now();
    if in_flight.fetch_add(1, Ordering::SeqCst) >= MAX_IN_FLIGHT {
        in_flight.fetch_sub(1, Ordering::SeqCst);
        tracing::warn!("pedidos do hook demais ao mesmo tempo; recusado");
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        let _ = stream.write_all(b"ERR ocupado\n");
        return;
    }
    let slot = Slot(Arc::clone(in_flight));
    let handler = Arc::clone(handler);
    let spawned = std::thread::Builder::new()
        .name("toolbox-hook-req".into())
        .spawn(move || {
            let _slot = slot;
            if let Err(e) = serve(stream, handler.as_ref(), accepted, hook_deadline) {
                tracing::debug!(error = %e, "cliente do hook");
            }
        });
    if let Err(e) = spawned {
        // A vaga é devolvida pelo `Drop` do `Slot` dentro da closure descartada.
        tracing::warn!(error = %e, "sem thread para o pedido do hook");
    }
}

fn serve(
    mut stream: UnixStream,
    handler: &dyn HookHandler,
    accepted: Instant,
    hook_deadline: Duration,
) -> io::Result<()> {
    let deadline = accepted + hook_deadline;
    let read_deadline = accepted + REQUEST_READ_DEADLINE;
    let text = match read_request(&mut stream, read_deadline) {
        Ok(text) => text,
        Err(e) => {
            stream.set_write_timeout(Some(Duration::from_millis(200)))?;
            // Motivo genérico: o cliente não mostra nem registra, só devolve o original.
            return writeln!(stream, "ERR pedido inválido").and(Err(e));
        }
    };
    let bytes_in = text.len();
    let (reply, after) = handler.reply(&text, deadline - REPLY_MARGIN);
    let (reply, after) = if reply.len() > MAX_REPLY {
        tracing::warn!(bytes_in, bytes_out = reply.len(), "resposta grande demais");
        (text, None)
    } else {
        drop(text);
        (reply, after)
    };
    tracing::info!(
        bytes_in,
        bytes_out = reply.len(),
        ms = accepted.elapsed().as_millis() as u64,
        "pedido do hook atendido"
    );
    let wait = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(50));
    stream.set_write_timeout(Some(wait))?;
    let mut out = format!("OK {}\n", reply.len()).into_bytes();
    out.extend_from_slice(reply.as_bytes());
    stream.write_all(&out)?;
    drop(stream);
    drop(out);
    drop(reply);
    if let Some(after) = after {
        after();
    }
    Ok(())
}

fn read_request(stream: &mut UnixStream, deadline: Instant) -> io::Result<String> {
    let invalid = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let header = read_header(stream, deadline)?;
    let len = header
        .strip_prefix("HOOK1 ")
        .and_then(|n| n.parse::<usize>().ok())
        .ok_or_else(|| invalid("cabeçalho"))?;
    if len > MAX_TEXT {
        return Err(invalid("texto grande demais"));
    }
    let body = read_exact_by(stream, len, deadline)?;
    String::from_utf8(body).map_err(|_| invalid("texto não é UTF-8"))
}

// ================================================================ install | uninstall | status

/// Pasta de dados do Handy (`app_data_dir` do Tauri, identificador `com.pais.handy`).
const HANDY_DIR: &str = "com.pais.handy";
/// Marcador deixado em `hooks/` quando o `install` criou a pasta: só então o `uninstall` a
/// apaga (e só vazia). O Handy só olha `hooks/transcription`.
const CREATED_MARKER: &str = ".toolboxd-criou-esta-pasta";

/// `$XDG_DATA_HOME` absoluto, ou `$HOME/.local/share`.
pub fn data_home() -> Option<PathBuf> {
    let abs = |v: std::ffi::OsString| Some(PathBuf::from(v)).filter(|p| p.is_absolute());
    std::env::var_os("XDG_DATA_HOME").and_then(abs).or_else(|| {
        std::env::var_os("HOME")
            .and_then(abs)
            .map(|h| h.join(".local/share"))
    })
}

/// Caminho do hook do Handy dentro de `data_home`.
pub fn hook_path(data_home: &Path) -> PathBuf {
    data_home
        .join(HANDY_DIR)
        .join("hooks")
        .join("transcription")
}

/// O que existe no caminho do hook.
#[derive(Debug, PartialEq, Eq)]
pub enum HookState {
    /// Nada no caminho.
    Absent,
    /// Link do ToolBox; `current` = aponta para este binário.
    Ours { target: PathBuf, current: bool },
    /// Outro arquivo ou link: hook do usuário, intocável.
    Foreign,
}

/// Um link é "nosso" se aponta para um arquivo chamado `toolboxd`.
pub fn state(hook: &Path, exe: &Path) -> io::Result<HookState> {
    let meta = match fs::symlink_metadata(hook) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(HookState::Absent),
        Err(e) => return Err(e),
    };
    if !meta.file_type().is_symlink() {
        return Ok(HookState::Foreign);
    }
    let target = fs::read_link(hook)?;
    if target.file_name() != Some(OsStr::new("toolboxd")) {
        return Ok(HookState::Foreign);
    }
    let current = fs::canonicalize(hook)
        .ok()
        .zip(fs::canonicalize(exe).ok())
        .is_some_and(|(a, b)| a == b);
    Ok(HookState::Ours { target, current })
}

/// Cria o link `hook → exe`. Nunca sobrescreve: um hook existente (do usuário ou um link do
/// ToolBox para outro binário) é recusado. Exige a pasta do Handy (não cria a de outro app).
pub fn install(hook: &Path, exe: &Path) -> Result<String, String> {
    let handy_dir = hook
        .parent()
        .and_then(Path::parent)
        .ok_or("caminho do hook sem pasta do Handy")?;
    if !handy_dir.is_dir() {
        return Err(format!(
            "pasta do Handy não encontrada: {} (o Handy está instalado e já foi aberto?)",
            handy_dir.display()
        ));
    }
    if !exe.is_absolute() {
        return Err(format!("binário sem caminho absoluto: {}", exe.display()));
    }
    match state(hook, exe).map_err(|e| format!("{}: {e}", hook.display()))? {
        HookState::Ours { current: true, .. } => {
            return Ok(format!(
                "já instalado: {} → {}",
                hook.display(),
                exe.display()
            ));
        }
        HookState::Ours { target, .. } => {
            return Err(format!(
                "{} já aponta para outro toolboxd ({}); rode `toolboxd handy-hook uninstall` \
                 com aquele binário ou remova o link à mão. Nada foi alterado.",
                hook.display(),
                target.display()
            ));
        }
        HookState::Foreign => {
            return Err(format!(
                "já existe um hook do usuário em {}; ele não será sobrescrito. Nada foi alterado.",
                hook.display()
            ));
        }
        HookState::Absent => {}
    }
    let hooks_dir = hook.parent().ok_or("caminho do hook sem pasta")?;
    let dir_err = |e: io::Error| format!("{}: {e}", hooks_dir.display());
    // `create_dir` (não `_all`): a pasta do Handy já existe; `AlreadyExists` = pasta do usuário.
    match fs::create_dir(hooks_dir) {
        Ok(()) => {
            fs::write(hooks_dir.join(CREATED_MARKER), "").map_err(dir_err)?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(dir_err(e)),
    }
    // `symlink` falha com AlreadyExists se algo surgir no caminho desde a checagem: sem corrida.
    std::os::unix::fs::symlink(exe, hook).map_err(|e| format!("{}: {e}", hook.display()))?;
    Ok(format!("instalado: {} → {}", hook.display(), exe.display()))
}

/// Remove o link, só se apontar para este binário (como o `install`, recusa o de outro
/// `toolboxd`). A pasta `hooks` só é apagada se foi o `install` que a criou e se ficar vazia.
pub fn uninstall(hook: &Path, exe: &Path) -> Result<String, String> {
    match state(hook, exe).map_err(|e| format!("{}: {e}", hook.display()))? {
        HookState::Absent => Ok(format!("não instalado: {}", hook.display())),
        HookState::Foreign => Err(format!(
            "{} não é do ToolBox; nada foi alterado",
            hook.display()
        )),
        HookState::Ours {
            target,
            current: false,
        } => Err(format!(
            "{} aponta para outro toolboxd ({}); rode `toolboxd handy-hook uninstall` com aquele \
             binário ou remova o link à mão. Nada foi alterado.",
            hook.display(),
            target.display()
        )),
        HookState::Ours { current: true, .. } => {
            fs::remove_file(hook).map_err(|e| format!("{}: {e}", hook.display()))?;
            if let Some(dir) = hook.parent() {
                let marker = dir.join(CREATED_MARKER);
                if fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file()) {
                    let _ = fs::remove_file(&marker);
                    // Só some se estiver vazia; senão o marcador volta, para a próxima vez.
                    if fs::remove_dir(dir).is_err() {
                        let _ = fs::write(&marker, "");
                    }
                }
            }
            Ok(format!("removido: {}", hook.display()))
        }
    }
}

/// Descrição do estado para `toolboxd handy-hook status`.
pub fn status(hook: &Path, exe: &Path) -> Result<String, String> {
    Ok(
        match state(hook, exe).map_err(|e| format!("{}: {e}", hook.display()))? {
            HookState::Absent => format!("não instalado: {}", hook.display()),
            HookState::Ours {
                target,
                current: true,
            } => format!("instalado: {} → {}", hook.display(), target.display()),
            HookState::Ours {
                target,
                current: false,
            } => format!(
                "instalado, mas aponta para outro binário: {} → {} (este é {})",
                hook.display(),
                target.display(),
                exe.display()
            ),
            HookState::Foreign => format!("hook do usuário (não é do ToolBox): {}", hook.display()),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::Mutex;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("toolboxd-hook-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Handler de teste: espera `delay` e devolve `f(texto)`; registra quantas vezes foi chamado.
    struct Fake {
        delay: Duration,
        calls: Mutex<usize>,
        f: fn(&str) -> String,
    }

    impl HookHandler for Fake {
        fn transcription(&self, text: &str, _deadline: Instant) -> String {
            *self.calls.lock().unwrap() += 1;
            std::thread::sleep(self.delay);
            (self.f)(text)
        }
    }

    fn server(dir: &Path, delay: Duration, f: fn(&str) -> String) -> (HookServer, Arc<Fake>) {
        let sock = dir.join(SOCKET_NAME);
        let fake = Arc::new(Fake {
            delay,
            calls: Mutex::new(0),
            f,
        });
        let mut srv = HookServer::bind(&sock).unwrap();
        srv.spawn(fake.clone()).unwrap();
        (srv, fake)
    }

    fn hook(input: &[u8], socket: Option<&Path>, deadline: Duration) -> (Vec<u8>, Outcome) {
        let mut out = Vec::new();
        let outcome = run_hook(Cursor::new(input.to_vec()), &mut out, socket, deadline);
        (out, outcome)
    }

    #[test]
    fn argv0_selects_hook_mode() {
        let yes = [
            "/home/u/.local/share/com.pais.handy/hooks/transcription",
            "hooks/transcription",
        ];
        for a in yes {
            assert!(is_hook_invocation(OsStr::new(a)), "{a}");
        }
        let no = [
            "toolboxd",
            "/usr/bin/toolboxd",
            "/x/hooks/transcription.sh",
            "/x/myhooks/transcription",
            "/x/hooks/transcription/y",
        ];
        for a in no {
            assert!(!is_hook_invocation(OsStr::new(a)), "{a}");
        }
    }

    #[test]
    fn roundtrip_through_the_daemon_with_permissions_and_cleanup() {
        let d = scratch("rt");
        let (srv, fake) = server(&d, Duration::ZERO, |t| t.to_uppercase());
        let sock = d.join(SOCKET_NAME);
        let mode = fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let (out, outcome) = hook(
            "olá, mundo\n".as_bytes(),
            Some(&sock),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Daemon);
        assert_eq!(out, "OLÁ, MUNDO\n".as_bytes());
        assert_eq!(*fake.calls.lock().unwrap(), 1);
        drop(srv);
        assert!(!sock.exists(), "Drop apaga o socket");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn identity_handler_echoes_and_empty_reply_means_paste_nothing() {
        assert_eq!(Identity.transcription("x y", Instant::now()), "x y");
        let d = scratch("empty-reply");
        let (_srv, _) = server(&d, Duration::ZERO, |_| String::new());
        let (out, outcome) = hook(b"cancelado", Some(&d.join(SOCKET_NAME)), HOOK_DEADLINE);
        assert_eq!(outcome, Outcome::Daemon);
        assert!(out.is_empty(), "vazio = o Handy não cola nada");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn voice_edit_hook_pastes_edited_text_and_never_falls_back_to_spoken_on_empty_reply() {
        let d = scratch("voice-edit");
        let (_srv, fake) = server(&d, Duration::ZERO, |spoken| {
            if spoken == "deixe formal" {
                "Prezado, segue o documento.".into()
            } else {
                String::new()
            }
        });
        let sock = d.join(SOCKET_NAME);
        let (out, outcome) = hook(b"deixe formal", Some(&sock), HOOK_DEADLINE);
        assert_eq!(outcome, Outcome::Daemon);
        assert_eq!(out, b"Prezado, segue o documento.");

        // Erro da IA ou ruído no modo editar: o daemon devolve `OK 0`, e o hook não cola a fala.
        let (out, outcome) = hook(b"falha da ia", Some(&sock), HOOK_DEADLINE);
        assert_eq!(outcome, Outcome::Daemon);
        assert!(out.is_empty(), "nunca cola a fala por cima da seleção");
        assert_eq!(*fake.calls.lock().unwrap(), 2);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_daemon_returns_the_original() {
        let d = scratch("absent");
        let (out, outcome) = hook(b"texto", Some(&d.join(SOCKET_NAME)), HOOK_DEADLINE);
        assert_eq!(out, b"texto");
        assert!(matches!(outcome, Outcome::Original(_)), "{outcome:?}");
        let (out, outcome) = hook(b"texto", None, HOOK_DEADLINE);
        assert_eq!(out, b"texto");
        assert!(matches!(outcome, Outcome::Original(_)), "{outcome:?}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn slow_daemon_returns_the_original_at_the_deadline() {
        let d = scratch("slow");
        let (_srv, _) = server(&d, Duration::from_secs(2), |t| t.to_uppercase());
        let started = Instant::now();
        let (out, outcome) = hook(
            b"devagar",
            Some(&d.join(SOCKET_NAME)),
            Duration::from_millis(300),
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "respeitou o prazo"
        );
        assert_eq!(out, b"devagar");
        assert_eq!(outcome, Outcome::Original("prazo esgotado".into()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn empty_text_writes_nothing_and_still_tells_the_daemon() {
        let d = scratch("empty");
        let (_srv, fake) = server(&d, Duration::ZERO, |_| "inventado".into());
        let (out, outcome) = hook(b"", Some(&d.join(SOCKET_NAME)), HOOK_DEADLINE);
        assert!(
            out.is_empty(),
            "nada a colar, mesmo que o daemon responda algo"
        );
        assert_eq!(outcome, Outcome::Empty);
        assert_eq!(*fake.calls.lock().unwrap(), 1, "HOOK1 0 consome a sessão");
        // Sem daemon: o mesmo desfecho, sem esperar.
        let started = Instant::now();
        let (out, outcome) = hook(b"", Some(&d.join("ausente.sock")), HOOK_DEADLINE);
        assert!(out.is_empty());
        assert_eq!(outcome, Outcome::Empty);
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn invalid_utf8_is_returned_byte_for_byte() {
        let d = scratch("utf8");
        let (_srv, fake) = server(&d, Duration::ZERO, |_| "inventado".into());
        let raw = b"ol\xe1 \xff\xfe fim";
        let (out, outcome) = hook(raw, Some(&d.join(SOCKET_NAME)), HOOK_DEADLINE);
        assert_eq!(out, raw);
        assert!(matches!(outcome, Outcome::Original(_)));
        assert_eq!(*fake.calls.lock().unwrap(), 0);
        // O servidor também recusa um pedido fora do UTF-8 (cliente que não seja o nosso).
        let mut s = UnixStream::connect(d.join(SOCKET_NAME)).unwrap();
        s.write_all(b"HOOK1 2\n\xff\xfe").unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("ERR "), "{reply}");
        assert_eq!(*fake.calls.lock().unwrap(), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn text_at_the_limit_goes_to_the_daemon_and_one_byte_more_does_not() {
        let d = scratch("limit");
        let (_srv, fake) = server(&d, Duration::ZERO, |t| t.replace('a', "b"));
        let sock = d.join(SOCKET_NAME);
        let at_limit = "a".repeat(MAX_TEXT);
        let (out, outcome) = hook(at_limit.as_bytes(), Some(&sock), HOOK_DEADLINE);
        assert_eq!(outcome, Outcome::Daemon);
        assert_eq!(out, "b".repeat(MAX_TEXT).as_bytes());
        // 64 KiB + 1 (e mais um pouco, para a cópia do resto do stdin): original inteiro.
        let over = "a".repeat(MAX_TEXT + 1 + 5000);
        let (out, outcome) = hook(over.as_bytes(), Some(&sock), HOOK_DEADLINE);
        assert_eq!(out, over.as_bytes());
        assert!(matches!(outcome, Outcome::Original(_)));
        assert_eq!(*fake.calls.lock().unwrap(), 1, "só o do limite chegou");
        // O servidor recusa um cabeçalho acima do limite sem ler o corpo.
        let mut s = UnixStream::connect(&sock).unwrap();
        s.write_all(format!("HOOK1 {}\n", MAX_TEXT + 1).as_bytes())
            .unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("ERR "), "{reply}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn malformed_replies_fall_back_to_the_original() {
        for reply in [
            &b"XX 3\nabc"[..],
            b"OK 10\nabc",
            b"OK abc\n",
            b"ERR ocupado\n",
            b"OK 2\n\xff\xfe",
            b"",
        ] {
            let d = scratch("bad");
            let sock = d.join(SOCKET_NAME);
            let listener = UnixListener::bind(&sock).unwrap();
            let reply = reply.to_vec();
            let fake = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let mut req = Vec::new();
                s.read_to_end(&mut req).unwrap();
                s.write_all(&reply).unwrap();
                req
            });
            let (out, outcome) = hook(b"original", Some(&sock), Duration::from_secs(2));
            assert_eq!(out, b"original");
            assert!(matches!(outcome, Outcome::Original(_)), "{outcome:?}");
            assert_eq!(fake.join().unwrap(), b"HOOK1 8\noriginal");
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn mute_client_does_not_hold_the_server() {
        let d = scratch("mute");
        let (_srv, _) = server(&d, Duration::ZERO, |t| t.to_uppercase());
        let sock = d.join(SOCKET_NAME);
        // Ocupa todas as vagas com clientes mudos; eles caem no prazo de leitura do pedido.
        let mute: Vec<_> = (0..MAX_IN_FLIGHT)
            .map(|_| UnixStream::connect(&sock).unwrap())
            .collect();
        // O servidor aceita os mudos de forma assíncrona: com a máquina carregada, 100 ms fixos
        // não bastavam. Sonda até as vagas estarem todas tomadas (uma sonda atendida antes disso
        // não ocupa vaga, porque termina logo).
        let started = std::time::Instant::now();
        let (out, outcome) = loop {
            let probe = hook(b"x", Some(&sock), Duration::from_secs(1));
            if probe.1 != Outcome::Daemon || started.elapsed() > Duration::from_secs(3) {
                break probe;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(out, b"x", "sem vaga: original");
        assert_eq!(outcome, Outcome::Original("daemon recusou".into()));
        std::thread::sleep(REQUEST_READ_DEADLINE + Duration::from_millis(300));
        let (out, outcome) = hook(b"x", Some(&sock), Duration::from_secs(1));
        assert_eq!((out, outcome), (b"X".to_vec(), Outcome::Daemon));
        drop(mute);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn install_never_overwrites_and_uninstall_is_symmetric() {
        let d = scratch("install");
        let data = d.join("share");
        let exe = d.join("bin/toolboxd");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "").unwrap();
        let hook = hook_path(&data);

        // Sem a pasta do Handy: recusa e não cria nada.
        assert!(install(&hook, &exe).unwrap_err().contains("pasta do Handy"));
        assert!(!data.exists());

        fs::create_dir_all(data.join(HANDY_DIR)).unwrap();
        assert_eq!(state(&hook, &exe).unwrap(), HookState::Absent);
        assert!(status(&hook, &exe).unwrap().starts_with("não instalado"));
        assert!(install(&hook, &exe).unwrap().starts_with("instalado"));
        assert_eq!(fs::read_link(&hook).unwrap(), exe);
        assert!(matches!(
            state(&hook, &exe).unwrap(),
            HookState::Ours { current: true, .. }
        ));
        assert!(install(&hook, &exe).unwrap().starts_with("já instalado"));
        assert!(status(&hook, &exe).unwrap().starts_with("instalado: "));

        // Outro binário toolboxd: status avisa, install recusa sem mexer.
        let other = d.join("outro/toolboxd");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, "").unwrap();
        assert!(status(&hook, &other).unwrap().contains("outro binário"));
        assert!(install(&hook, &other).is_err());
        assert!(
            uninstall(&hook, &other)
                .unwrap_err()
                .contains("outro toolboxd")
        );
        assert_eq!(fs::read_link(&hook).unwrap(), exe);

        assert!(uninstall(&hook, &exe).unwrap().starts_with("removido"));
        assert!(!hook.exists());
        assert!(
            !hook.parent().unwrap().exists(),
            "pasta hooks vazia removida"
        );
        assert!(uninstall(&hook, &exe).unwrap().starts_with("não instalado"));

        // Pasta `hooks` que já existia (do usuário): fica, mesmo vazia.
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        assert!(install(&hook, &exe).unwrap().starts_with("instalado"));
        assert!(!hook.parent().unwrap().join(CREATED_MARKER).exists());
        assert!(uninstall(&hook, &exe).unwrap().starts_with("removido"));
        assert!(
            hook.parent().unwrap().is_dir(),
            "pasta do usuário preservada"
        );
        // Criada pelo install, mas com outro arquivo dentro: fica, com o marcador.
        fs::remove_dir(hook.parent().unwrap()).unwrap();
        assert!(install(&hook, &exe).unwrap().starts_with("instalado"));
        let other_file = hook.parent().unwrap().join("outro");
        fs::write(&other_file, "x").unwrap();
        assert!(uninstall(&hook, &exe).unwrap().starts_with("removido"));
        assert!(other_file.exists());
        assert!(hook.parent().unwrap().join(CREATED_MARKER).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn user_hooks_are_never_touched() {
        let d = scratch("foreign");
        let data = d.join("share");
        let exe = d.join("toolboxd");
        fs::write(&exe, "").unwrap();
        let hook = hook_path(&data);
        fs::create_dir_all(hook.parent().unwrap()).unwrap();

        // Script do usuário.
        fs::write(&hook, "#!/bin/sh\ncat\n").unwrap();
        assert_eq!(state(&hook, &exe).unwrap(), HookState::Foreign);
        assert!(
            install(&hook, &exe)
                .unwrap_err()
                .contains("não será sobrescrito")
        );
        assert!(uninstall(&hook, &exe).is_err());
        assert_eq!(fs::read_to_string(&hook).unwrap(), "#!/bin/sh\ncat\n");
        assert!(status(&hook, &exe).unwrap().starts_with("hook do usuário"));

        // Link do usuário para outro programa, e link quebrado: também intocáveis.
        fs::remove_file(&hook).unwrap();
        std::os::unix::fs::symlink("/usr/bin/cat", &hook).unwrap();
        assert!(install(&hook, &exe).is_err());
        assert!(uninstall(&hook, &exe).is_err());
        fs::remove_file(&hook).unwrap();
        std::os::unix::fs::symlink(d.join("sumiu"), &hook).unwrap();
        assert_eq!(state(&hook, &exe).unwrap(), HookState::Foreign);
        assert!(install(&hook, &exe).is_err());
        assert_eq!(fs::read_link(&hook).unwrap(), d.join("sumiu"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn voice_card_window_target_hook_replies_empty_and_delivers_in_memory() {
        struct WindowHandler(Mutex<Option<String>>);
        impl HookHandler for WindowHandler {
            fn transcription(&self, text: &str, _deadline: Instant) -> String {
                *self.0.lock().unwrap() = Some(text.to_owned());
                String::new()
            }
        }
        let d = scratch("window-target");
        let sock = d.join(SOCKET_NAME);
        let handler = Arc::new(WindowHandler(Mutex::new(None)));
        let mut srv = HookServer::bind(&sock).unwrap();
        srv.spawn(handler.clone()).unwrap();

        let (out, outcome) = hook(b"ajuste para a janela", Some(&sock), HOOK_DEADLINE);
        assert_eq!(outcome, Outcome::Daemon);
        assert!(
            out.is_empty(),
            "destino de janela devolve OK 0 (nada colado)"
        );
        assert_eq!(
            handler.0.lock().unwrap().as_deref(),
            Some("ajuste para a janela")
        );
        drop(srv);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn voice_card_window_target_transport_error_suppresses_output_while_normal_keeps_fallback() {
        let d = scratch("window-transport-err");
        let sock = d.join(SOCKET_NAME);
        let marker = window_marker_path(&sock);

        // 1. Daemon ausente COM marcador de janela: saída vazia (nunca cola a instrução falada).
        fs::write(&marker, b"").unwrap();
        let (out, outcome) = hook(b"deixe mais curto", Some(&sock), HOOK_DEADLINE);
        assert!(
            out.is_empty(),
            "falha de socket com destino de janela não pode colar a fala"
        );
        assert!(
            matches!(outcome, Outcome::WindowSuppressed(_)),
            "{outcome:?}"
        );
        assert!(
            !marker.exists(),
            "marcador consumido para não suprimir um ditado manual posterior"
        );

        // 2. Daemon ausente SEM marcador (ditado comum): mantém o fallback do original!
        let (out, outcome) = hook(b"ditado normal", Some(&sock), HOOK_DEADLINE);
        assert_eq!(out, b"ditado normal");
        assert!(matches!(outcome, Outcome::Original(_)), "{outcome:?}");

        // 3. Socket devolvendo ERR (ex.: ocupado) COM marcador de janela: saída vazia!
        let listener = UnixListener::bind(&sock).unwrap();
        let err_server = std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.write_all(b"ERR ocupado\n");
            }
        });
        fs::write(&marker, b"").unwrap();
        let (out, outcome) = hook(b"resuma em topicos", Some(&sock), HOOK_DEADLINE);
        err_server.join().unwrap();
        assert!(
            out.is_empty(),
            "ERR com destino de janela mantém saída vazia"
        );
        assert!(
            matches!(outcome, Outcome::WindowSuppressed(_)),
            "{outcome:?}"
        );

        // 4. Socket devolvendo ERR SEM marcador (ditado comum): mantém o fallback do original!
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        let err_server = std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.write_all(b"ERR ocupado\n");
            }
        });
        let (out, outcome) = hook(b"ditado comum", Some(&sock), HOOK_DEADLINE);
        err_server.join().unwrap();
        assert_eq!(out, b"ditado comum");
        assert!(matches!(outcome, Outcome::Original(_)), "{outcome:?}");

        let _ = fs::remove_dir_all(&d);
    }
}
