//! IPC local: socket Unix em `$XDG_RUNTIME_DIR/toolbox.sock`, permissão 0600, nada em rede.
//!
//! Protocolo: o cliente envia uma linha (`pause`, `resume`, `toggle`, `menu`, `reload`, `quit`,
//! `dictate [modo]`, `dictate-stop`, `dictate-cancel`, `dictate-toggle`, `clip`, `clip-clear` ou
//! `test-theme`) e recebe uma linha:
//! `ok` (comando aceito e entregue ao laço) ou `erro: <motivo>`. O modo do `dictate` é validado
//! por `DictationMode::parse`; se ele existe na configuração, quem decide é o laço.
//!
//! `test-theme` ("Testar na tela" das configurações) não leva o tema na linha: a janela grava o
//! tema em edição em [`TEST_THEME_FILE`], ao lado do socket. Antes de responder, a IPC confere o
//! arquivo (comum, sem link, do próprio usuário, permissão 0600, no máximo
//! [`MAX_TEST_THEME_BYTES`]) e o resolve no catálogo (prontos e `themes/*.toml`), com a mesma
//! validação dos temas do usuário; só um tema válido chega ao laço, como
//! [`DaemonEvent::ThemeTest`]. Qualquer outro problema volta como `erro: …`, inclusive um menu
//! já aberto na tela ([`MENU_ALREADY_OPEN`], pelo estado que o laço publica em
//! [`Server::with_menu_flag`]). Sem overlay, `test-theme` e `menu` respondem
//! [`OVERLAY_UNAVAILABLE`] ([`Server::with_overlay_flag`]). Lido o arquivo (já conferido), a IPC o apaga: um `test-theme`
//! posterior não reabre o último tema testado.
//!
//! A linha precisa chegar inteira (terminada em `\n`, no máximo [`MAX_LINE`] bytes) dentro de
//! [`REQUEST_DEADLINE`], contado do `accept`; senão a conexão é recusada. A posse do socket é
//! serializada por `flock` em `toolbox.lock`: só a instância dona testa, apaga e cria o socket.
//! Quem só segura o lock por um instante (um daemon antigo saindo, um diagnóstico de outra
//! versão) não impede a partida: o `bind` tenta de novo por até [`LOCK_RETRY`].

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use toolbox_core::{CtlCommand, DaemonEvent, DictationMode, Theme};

/// Prazo total de uma requisição (ler a linha e responder): um cliente lento ou mudo não segura
/// a thread da IPC por mais que isto, mesmo mandando um byte de cada vez.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(1);
/// Por quanto tempo o `bind` insiste no `flock` antes de desistir (só na partida).
pub const LOCK_RETRY: Duration = Duration::from_millis(200);
/// Intervalo entre as tentativas do `flock`.
const LOCK_STEP: Duration = Duration::from_millis(20);
/// Tempo de espera do cliente `toolboxd ctl` pela resposta.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);
/// Tamanho máximo da linha, sem o `\n`.
pub const MAX_LINE: usize = 64;
/// Maior texto do `studio-copy`: o mesmo teto do monitor de clipboard (2 MiB).
pub const MAX_STUDIO_COPY: usize = toolbox_linux::clipboard::MAX_TEXT_BYTES;
/// Prazo para receber o corpo do `studio-copy` (até 2 MiB num socket local).
const STUDIO_COPY_DEADLINE: Duration = Duration::from_secs(3);

/// Quem põe o texto do Estúdio no clipboard (o monitor do compositor, que mantém a oferta
/// viva depois que a janela fecha). Preenchido pelo `main` quando o clipboard sobe.
/// A função que oferece o texto no clipboard.
pub type StudioCopyFn = dyn Fn(&str) -> Result<(), String> + Send + Sync;

#[derive(Clone)]
pub struct StudioCopy(pub Arc<StudioCopyFn>);

impl std::fmt::Debug for StudioCopy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StudioCopy")
    }
}
/// Tema em edição do "Testar na tela", gravado pela janela de configurações ao lado do socket.
pub const TEST_THEME_FILE: &str = "toolbox-test-theme.toml";
/// Maior tema aceito no teste: o mesmo teto dos temas do usuário.
pub const MAX_TEST_THEME_BYTES: u64 = 64 * 1024;
/// Prefixo do nome do tema em teste no catálogo de prova da IPC; nunca é gravado. Todo nome
/// válido de tema também pode ser o de um arquivo do usuário, então o nome usado é o primeiro
/// livre ([`test_theme_name`]): o tema em teste nunca substitui um tema do usuário, e nenhum
/// tema do usuário herda dele (uma base que não existe já tira o tema do catálogo).
const TEST_THEME_NAME: &str = "teste-na-tela";
/// Resposta do `test-theme` com um menu já aberto (a janela de configurações a reconhece).
pub const MENU_ALREADY_OPEN: &str = "já há um menu aberto";
/// Resposta do `test-theme` e do `menu` sem overlay (não subiu, ou a thread dele terminou).
pub const OVERLAY_UNAVAILABLE: &str = "overlay indisponível";

/// `$XDG_RUNTIME_DIR`, se for absoluto.
fn runtime_dir() -> io::Result<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR não definido"))
}

pub fn socket_path() -> io::Result<PathBuf> {
    Ok(runtime_dir()?.join("toolbox.sock"))
}

/// Socket do hook do Handy (`crate::hook`), separado do de controle: outro protocolo e prazo.
pub fn hook_socket_path() -> io::Result<PathBuf> {
    Ok(runtime_dir()?.join(crate::hook::SOCKET_NAME))
}

/// Comandos aceitos, para as mensagens de uso e de erro.
pub const COMMANDS: &str = "pause|resume|toggle|menu|reload|quit|dictate [modo]|dictate-stop|dictate-cancel|dictate-toggle|clip|clip-clear|repetir|test-theme";

pub fn parse_command(line: &str) -> Result<CtlCommand, String> {
    let line = line.trim();
    if let Some(mode) = line.strip_prefix("dictate ") {
        return DictationMode::parse(mode).map(|m| CtlCommand::Dictate(Some(m)));
    }
    match line {
        "dictate" => Ok(CtlCommand::Dictate(None)),
        "dictate-stop" => Ok(CtlCommand::DictateStop),
        "dictate-cancel" => Ok(CtlCommand::DictateCancel),
        "dictate-toggle" => Ok(CtlCommand::DictateToggle),
        "clip-clear" => Ok(CtlCommand::ClipClear),
        "clip" => Ok(CtlCommand::ClipHistory),
        "repetir" => Ok(CtlCommand::Repeat),
        "test-theme" => Ok(CtlCommand::TestTheme),
        "pause" => Ok(CtlCommand::Pause),
        "resume" => Ok(CtlCommand::Resume),
        "toggle" => Ok(CtlCommand::Toggle),
        "menu" => Ok(CtlCommand::OpenMenu),
        "reload" => Ok(CtlCommand::ReloadConfig),
        "quit" => Ok(CtlCommand::Quit),
        other => Err(format!("comando desconhecido {other:?} (use {COMMANDS})")),
    }
}

/// Socket em escuta; apaga o arquivo no `Drop`.
#[derive(Debug)]
pub struct Server {
    path: PathBuf,
    listener: Option<UnixListener>,
    /// De onde o `test-theme` lê o tema e os temas do usuário que ele pode herdar.
    tester: ThemeTester,
    /// Cópia do Estúdio (`studio-copy`); vazio até o clipboard subir.
    studio_copy: Arc<OnceLock<StudioCopy>>,
    /// `flock` exclusivo em `toolbox.lock`; solto depois de apagar o socket (ordem dos campos e
    /// `Drop`). O arquivo de lock nunca é apagado, para não abrir corrida entre instâncias.
    _lock: File,
}

impl Server {
    /// Cria o socket. Recusa se outro daemon já atende nesse caminho; um socket velho (de um
    /// daemon que morreu) é apagado.
    pub fn bind(path: &Path) -> io::Result<Server> {
        let lock_path = path.with_extension("lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", lock_path.display())))?;
        let give_up = Instant::now() + LOCK_RETRY;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < give_up => {
                    std::thread::sleep(LOCK_STEP);
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("outro toolboxd é dono de {}", lock_path.display()),
                    ));
                }
                Err(TryLockError::Error(e)) => return Err(e),
            }
        }
        // Daqui em diante só esta instância mexe no socket.
        if path.exists() {
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("outro toolboxd já atende em {}", path.display()),
                ));
            }
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        // `$XDG_RUNTIME_DIR` já é 0700 do usuário, então a janela entre o bind e o chmod não
        // expõe o socket a outros usuários; o 0600 é a segunda camada.
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Server {
            path: path.to_owned(),
            listener: Some(listener),
            tester: ThemeTester {
                file: path.with_file_name(TEST_THEME_FILE),
                themes_dir: None,
                menu_open: Arc::new(AtomicBool::new(false)),
                overlay: Arc::new(AtomicBool::new(true)),
            },
            studio_copy: Arc::new(OnceLock::new()),
            _lock: lock,
        })
    }

    /// Pasta dos temas do usuário (`themes/`), para o tema em teste herdar deles. Sem ela, o
    /// teste só conhece os temas prontos.
    pub fn with_themes_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.tester.themes_dir = dir;
        self
    }

    /// Estado "há um menu aberto", que o laço atualiza a cada evento: com ele ligado, o
    /// `test-theme` responde [`MENU_ALREADY_OPEN`] em vez de `ok`.
    pub fn with_menu_flag(mut self, menu_open: Arc<AtomicBool>) -> Self {
        self.tester.menu_open = menu_open;
        self
    }

    /// Estado "o overlay está de pé", que o laço publica: desligado, `test-theme` e `menu`
    /// respondem [`OVERLAY_UNAVAILABLE`] em vez de um `ok` que não abre nada.
    pub fn with_overlay_flag(mut self, overlay: Arc<AtomicBool>) -> Self {
        self.tester.overlay = overlay;
        self
    }

    /// Onde o `main` põe a cópia do Estúdio quando o clipboard sobe.
    pub fn studio_copy_slot(&self) -> Arc<OnceLock<StudioCopy>> {
        self.studio_copy.clone()
    }

    /// Atende numa thread própria (bloqueada em `accept`, sem polling).
    pub fn spawn(&mut self, tx: Sender<DaemonEvent>) -> io::Result<JoinHandle<()>> {
        let listener = self
            .listener
            .take()
            .ok_or_else(|| io::Error::other("servidor de IPC já iniciado"))?;
        let tester = self.tester.clone();
        let studio_copy = self.studio_copy.clone();
        std::thread::Builder::new()
            .name("toolbox-ipc".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    match conn {
                        Ok(s) => {
                            if let Err(e) = serve(s, &tx, &tester, &studio_copy) {
                                tracing::debug!(error = %e, "cliente de IPC");
                            }
                        }
                        Err(e) => tracing::warn!(error = %e, "accept na IPC"),
                    }
                }
            })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Lê uma linha completa até `deadline`. `Ok(Err(motivo))` = requisição inválida (responder).
fn read_request(
    stream: &mut UnixStream,
    deadline: Instant,
) -> io::Result<Result<(String, Vec<u8>), String>> {
    let mut buf = Vec::with_capacity(MAX_LINE + 1);
    let mut chunk = [0u8; MAX_LINE + 1];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Err("tempo esgotado antes do fim da linha".into()));
        }
        stream.set_read_timeout(Some(left))?;
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(Err("tempo esgotado antes do fim da linha".into()));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            return Ok(Err("linha incompleta (sem \\n)".into()));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.iter().position(|&b| b == b'\n') {
            if end > MAX_LINE {
                return Ok(Err(format!("linha maior que {MAX_LINE} bytes")));
            }
            let rest = buf[end + 1..].to_vec();
            return Ok(String::from_utf8(buf[..end].to_vec())
                .map(|line| (line, rest))
                .map_err(|_| "linha não é UTF-8".to_owned()));
        }
        if buf.len() > MAX_LINE {
            return Ok(Err(format!("linha maior que {MAX_LINE} bytes")));
        }
    }
}

/// Caminhos do `test-theme`.
#[derive(Debug, Clone)]
struct ThemeTester {
    file: PathBuf,
    themes_dir: Option<PathBuf>,
    /// Publicado pelo laço: há um menu aberto na tela.
    menu_open: Arc<AtomicBool>,
    /// Publicado pelo laço: o overlay está de pé.
    overlay: Arc<AtomicBool>,
}

/// Lê o tema em teste só se o arquivo for comum (nunca um link, que o `O_NOFOLLOW` recusa, nem
/// um FIFO, que o `O_NONBLOCK` não deixa travar), do próprio usuário, sem permissão para grupo
/// ou outros e dentro do teto. A checagem é pelo `fstat` do descritor aberto: o que se lê é o
/// que foi conferido. Conferido o arquivo, ele é apagado (seja qual for o conteúdo): o tema
/// em teste vale para um pedido só.
fn read_test_theme(path: &Path) -> Result<String, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "nenhum tema em teste".to_owned(),
            _ => "tema em teste ilegível".to_owned(),
        })?;
    let meta = file
        .metadata()
        .map_err(|_| "tema em teste ilegível".to_owned())?;
    if !meta.is_file() || meta.uid() != toolbox_linux::effective_uid() || meta.mode() & 0o077 != 0 {
        return Err(
            "o tema em teste precisa ser um arquivo comum do usuário, com permissão 0600".into(),
        );
    }
    // O descritor continua lendo o conteúdo depois do unlink. `$XDG_RUNTIME_DIR` é 0700 do
    // usuário: ninguém troca o arquivo entre o `fstat` e o unlink.
    if let Err(e) = std::fs::remove_file(path) {
        tracing::debug!(error = %e, "tema em teste não foi apagado");
    }
    if meta.len() > MAX_TEST_THEME_BYTES {
        return Err(format!(
            "tema em teste maior que {} KiB",
            MAX_TEST_THEME_BYTES / 1024
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_TEST_THEME_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "tema em teste ilegível".to_owned())?;
    if bytes.len() as u64 > MAX_TEST_THEME_BYTES {
        return Err(format!(
            "tema em teste maior que {} KiB",
            MAX_TEST_THEME_BYTES / 1024
        ));
    }
    String::from_utf8(bytes).map_err(|_| "tema em teste não é UTF-8".to_owned())
}

/// Resolve o tema em teste como um tema do usuário: herança, paleta e validação do núcleo, e
/// nada de `[[motion.variant]]` próprio. Os erros vão a quem pediu, nunca ao log.
/// O tema em teste e as preferências globais em edição que vieram com ele (`None` num arquivo
/// de uma versão anterior das configurações).
fn load_test_theme(
    tester: &ThemeTester,
) -> Result<(Theme, Option<toolbox_core::config::MotionPreferences>), String> {
    let (source, preferences) =
        toolbox_core::config::split_test_theme(&read_test_theme(&tester.file)?)?;
    let mut catalog = toolbox_radial::builtin_catalog();
    if let Some(dir) = &tester.themes_dir {
        // Um tema do usuário quebrado não impede o teste de outro; o daemon já o aponta.
        let _ = crate::settings::load_user_themes(dir, &mut catalog);
    }
    let name = test_theme_name(&catalog);
    catalog
        .add_user(&name, &source)
        .and_then(|()| catalog.resolve(&name))
        .map(|theme| (theme, preferences))
        .map_err(|e| format!("tema inválido: {e}"))
}

/// O primeiro nome livre no catálogo de prova, a partir de [`TEST_THEME_NAME`]. Termina: o
/// catálogo tem no máximo os temas prontos mais `MAX_USER_THEMES`.
fn test_theme_name(catalog: &toolbox_core::ThemeCatalog) -> String {
    let mut name = TEST_THEME_NAME.to_owned();
    let mut n = 2u32;
    while catalog.contains(&name) {
        name = format!("{TEST_THEME_NAME}-{n}");
        n += 1;
    }
    name
}

/// `studio-copy <n>\n` + n bytes: o Estúdio entrega o texto copiado para o daemon manter no
/// clipboard. Tamanho acima do teto é recusado antes de ler o corpo. O log só leva bytes.
fn studio_copy_request(
    stream: &mut UnixStream,
    size: &str,
    already: &[u8],
    studio_copy: &OnceLock<StudioCopy>,
) -> Result<(), String> {
    let n: usize = size
        .trim()
        .parse()
        .map_err(|_| "tamanho inválido no studio-copy".to_owned())?;
    if n > MAX_STUDIO_COPY {
        return Err(format!(
            "texto maior que {} MiB",
            MAX_STUDIO_COPY / (1024 * 1024)
        ));
    }
    if already.len() > n {
        return Err("mais bytes do que o declarado".into());
    }
    let mut body = Vec::with_capacity(n);
    body.extend_from_slice(already);
    let deadline = Instant::now() + STUDIO_COPY_DEADLINE;
    let mut chunk = vec![0u8; 64 * 1024];
    while body.len() < n {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("tempo esgotado antes do fim do texto".into());
        }
        stream
            .set_read_timeout(Some(left))
            .map_err(|_| "falha no socket".to_owned())?;
        let want = (n - body.len()).min(chunk.len());
        match stream.read(&mut chunk[..want]) {
            Ok(0) => return Err("o texto chegou incompleto".into()),
            Ok(k) => body.extend_from_slice(&chunk[..k]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err("tempo esgotado antes do fim do texto".into()),
        }
    }
    let text = String::from_utf8(body).map_err(|_| "o texto não é UTF-8".to_owned())?;
    let copy = studio_copy
        .get()
        .ok_or_else(|| "clipboard indisponível".to_owned())?;
    let result = (copy.0)(&text);
    tracing::info!(
        bytes = text.len(),
        resultado = if result.is_ok() { "ok" } else { "falhou" },
        "studio-copy"
    );
    result
}

fn serve(
    mut stream: UnixStream,
    tx: &Sender<DaemonEvent>,
    tester: &ThemeTester,
    studio_copy: &OnceLock<StudioCopy>,
) -> io::Result<()> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    let request = read_request(&mut stream, deadline)?;
    if let Ok((line, rest)) = &request
        && let Some(size) = line.strip_prefix("studio-copy ")
    {
        let reply = match studio_copy_request(&mut stream, size, rest, studio_copy) {
            Ok(()) => "ok".to_owned(),
            Err(e) => format!("erro: {e}"),
        };
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;
        return writeln!(stream, "{reply}");
    }
    let event = request
        .map(|(line, _)| line)
        .and_then(|l| parse_command(&l))
        .and_then(|cmd| {
            tracing::info!(?cmd, "comando pela IPC");
            match cmd {
                CtlCommand::TestTheme => {
                    // Lê (e apaga) o arquivo antes: mesmo recusado, o pedido o consome.
                    let (theme, preferences) = load_test_theme(tester)?;
                    if !tester.overlay.load(Ordering::Acquire) {
                        return Err(OVERLAY_UNAVAILABLE.to_owned());
                    }
                    // Corrida aceita: as bandeiras são o que o laço publicou depois do último
                    // evento. Se um gesto (ou `ctl menu`) abrir o menu entre esta leitura e o
                    // laço tratar o `ThemeTest`, a resposta é `ok` e o laço ignora o pedido em
                    // silêncio (registra no log); o menu do gesto não é afetado. Garantir a
                    // resposta exigiria um canal de volta do laço.
                    if tester.menu_open.load(Ordering::Acquire) {
                        return Err(MENU_ALREADY_OPEN.to_owned());
                    }
                    Ok(DaemonEvent::ThemeTest(Box::new(theme), preferences))
                }
                CtlCommand::OpenMenu if !tester.overlay.load(Ordering::Acquire) => {
                    Err(OVERLAY_UNAVAILABLE.to_owned())
                }
                cmd => Ok(DaemonEvent::Ctl(cmd)),
            }
        });
    let reply = match event {
        Ok(event) => {
            if tx.send(event).is_ok() {
                "ok".to_owned()
            } else {
                "erro: daemon encerrando".to_owned()
            }
        }
        Err(e) => format!("erro: {e}"),
    };
    // A resposta também cabe no prazo (com um mínimo para não falhar à toa no limite).
    let left = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(50));
    stream.set_write_timeout(Some(left))?;
    writeln!(stream, "{reply}")
}

/// Cliente: envia `cmd` e devolve a resposta do daemon.
pub fn send(path: &Path, cmd: &str) -> io::Result<String> {
    let mut s = UnixStream::connect(path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("{}: {e} (o toolboxd está rodando?)", path.display()),
        )
    })?;
    s.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    writeln!(s, "{}", cmd.trim())?;
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply)?;
    Ok(reply.trim_end().to_owned())
}

/// Cliente do `studio-copy`: entrega `text` para o daemon manter no clipboard.
pub fn send_copy(path: &Path, text: &str) -> io::Result<String> {
    let mut s = UnixStream::connect(path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("{}: {e} (o toolboxd está rodando?)", path.display()),
        )
    })?;
    s.set_read_timeout(Some(STUDIO_COPY_DEADLINE + CLIENT_TIMEOUT))?;
    s.set_write_timeout(Some(CLIENT_TIMEOUT))?;
    writeln!(s, "studio-copy {}", text.len())?;
    s.write_all(text.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply)?;
    Ok(reply.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("toolboxd-ipc-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn ctl_repetir_parses() {
        assert_eq!(parse_command("repetir\n"), Ok(CtlCommand::Repeat));
        assert!(parse_command("repetir agora").is_err());
        assert!(COMMANDS.split('|').any(|c| c == "repetir"));
    }

    #[test]
    fn parses_the_six_commands() {
        assert_eq!(parse_command("pause\n"), Ok(CtlCommand::Pause));
        assert_eq!(parse_command(" resume "), Ok(CtlCommand::Resume));
        assert_eq!(parse_command("toggle"), Ok(CtlCommand::Toggle));
        assert_eq!(parse_command("menu"), Ok(CtlCommand::OpenMenu));
        assert_eq!(parse_command("reload"), Ok(CtlCommand::ReloadConfig));
        assert_eq!(parse_command("quit"), Ok(CtlCommand::Quit));
        assert!(parse_command("rm -rf /").is_err());
        assert!(parse_command("").is_err());
    }

    #[test]
    fn parses_dictation_commands_with_validated_mode() {
        assert_eq!(parse_command("dictate"), Ok(CtlCommand::Dictate(None)));
        assert_eq!(
            parse_command("dictate corrigido\n"),
            Ok(CtlCommand::Dictate(Some(
                DictationMode::parse("corrigido").unwrap()
            )))
        );
        assert_eq!(
            parse_command("dictate normal"),
            Ok(CtlCommand::Dictate(Some(DictationMode::Plain)))
        );
        assert_eq!(parse_command("dictate-stop"), Ok(CtlCommand::DictateStop));
        assert_eq!(parse_command("clip-clear"), Ok(CtlCommand::ClipClear));
        assert_eq!(parse_command("clip"), Ok(CtlCommand::ClipHistory));
        assert_eq!(
            parse_command("dictate-cancel"),
            Ok(CtlCommand::DictateCancel)
        );
        assert_eq!(
            parse_command("dictate-toggle"),
            Ok(CtlCommand::DictateToggle)
        );
        for bad in [
            "dictate Corrigido",
            "dictate ../x",
            "dictate a b",
            "dictate  corrigido",
            "dictatecorrigido",
            &format!("dictate {}", "a".repeat(33)),
        ] {
            assert!(parse_command(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn dictate_with_mode_crosses_the_socket() {
        let d = scratch("dictate");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        srv.spawn(tx).unwrap();
        assert_eq!(send(&sock, "dictate topicos").unwrap(), "ok");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(DaemonEvent::Ctl(CtlCommand::Dictate(Some(
                DictationMode::parse("topicos").unwrap()
            ))))
        );
        assert!(
            send(&sock, "dictate TOPICOS")
                .unwrap()
                .starts_with("erro: ")
        );
        assert!(rx.try_recv().is_err());
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn roundtrip_permissions_refusal_and_cleanup() {
        let d = scratch("rt");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        srv.spawn(tx).unwrap();

        assert_eq!(send(&sock, "pause").unwrap(), "ok");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(DaemonEvent::Ctl(CtlCommand::Pause))
        );
        assert!(send(&sock, "banana").unwrap().starts_with("erro: "));
        assert!(rx.try_recv().is_err(), "comando inválido não chega ao laço");

        // um segundo daemon no mesmo caminho é recusado e não apaga o socket vivo
        let e = Server::bind(&sock).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AddrInUse);
        assert_eq!(send(&sock, "quit").unwrap(), "ok");

        drop(srv);
        assert!(!sock.exists(), "Drop apaga o socket");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn line_must_be_complete_and_exact() {
        let d = scratch("line");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        srv.spawn(tx).unwrap();
        // "quit" + lixo na mesma linha: recusado (antes o take(64) truncava e aceitava)
        let pad = format!("quit{}lixo", " ".repeat(70));
        assert!(send(&sock, &pad).unwrap().starts_with("erro: "));
        assert!(send(&sock, "quit lixo").unwrap().starts_with("erro: "));
        // sem \n: o cliente fecha a escrita e o servidor recusa
        let mut s = UnixStream::connect(&sock).unwrap();
        s.write_all(b"quit").unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("erro: "), "{reply}");
        assert!(rx.try_recv().is_err(), "nada inválido chega ao laço");
        // exatamente MAX_LINE bytes ainda é linha válida (comando desconhecido, mas lido inteiro)
        let r = send(&sock, &"x".repeat(MAX_LINE)).unwrap();
        assert!(r.contains("comando desconhecido"), "{r}");
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn slow_client_is_cut_at_the_request_deadline() {
        let d = scratch("slow");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        srv.spawn(tx).unwrap();
        // cliente A manda um byte a cada 300 ms, para sempre (antes: timeout por read renovado)
        let sock_a = sock.clone();
        let slow = std::thread::spawn(move || {
            let mut a = UnixStream::connect(&sock_a).unwrap();
            for _ in 0..10 {
                if a.write_all(b"p").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        });
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        assert_eq!(send(&sock, "pause").unwrap(), "ok");
        let waited = t.elapsed();
        assert!(waited < Duration::from_millis(1500), "B esperou {waited:?}");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(DaemonEvent::Ctl(CtlCommand::Pause))
        );
        slow.join().unwrap();
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn lock_serializes_ownership_even_with_stale_socket() {
        let d = scratch("lock");
        let sock = d.join("toolbox.sock");
        drop(UnixListener::bind(&sock).unwrap()); // socket velho
        let first = Server::bind(&sock).unwrap();
        // o segundo nem testa nem apaga: perde no flock
        let e = Server::bind(&sock).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AddrInUse);
        assert!(e.to_string().contains("dono"), "{e}");
        assert!(sock.exists(), "o socket do dono continua lá");
        drop(first);
        assert!(!sock.exists());
        // lock solto: uma nova instância assume
        let again = Server::bind(&sock).unwrap();
        drop(again);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn brief_lock_holder_does_not_prevent_startup() {
        let d = scratch("brief");
        let sock = d.join("toolbox.sock");
        let lock = File::create(sock.with_extension("lock")).unwrap();
        lock.lock_shared().unwrap(); // como um diagnóstico antigo, por um instante
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(lock);
        });
        let started = Instant::now();
        let srv = Server::bind(&sock).expect("sobe depois que o lock sai");
        assert!(started.elapsed() < LOCK_RETRY + Duration::from_millis(100));
        release.join().unwrap();
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stale_socket_is_replaced() {
        let d = scratch("stale");
        let sock = d.join("toolbox.sock");
        drop(UnixListener::bind(&sock).unwrap()); // arquivo fica, ninguém escuta
        assert!(sock.exists());
        let srv = Server::bind(&sock).unwrap();
        assert!(sock.exists());
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Grava o tema em teste com a permissão pedida.
    fn write_test_theme(dir: &Path, source: &str, mode: u32) {
        let path = dir.join(TEST_THEME_FILE);
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn test_theme_is_a_command_without_arguments() {
        assert_eq!(parse_command("test-theme\n"), Ok(CtlCommand::TestTheme));
        assert!(parse_command("test-theme ../x").is_err());
        assert!(parse_command("test-theme jellykit").is_err());
        assert!(COMMANDS.contains("test-theme"));
    }

    #[test]
    fn test_theme_crosses_the_socket_validated_and_resolved() {
        let d = scratch("theme-ok");
        let sock = d.join("toolbox.sock");
        let themes = d.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(
            themes.join("meu.toml"),
            "base = \"jellykit\"\ntitle = \"Meu\"\n",
        )
        .unwrap();
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock)
            .unwrap()
            .with_themes_dir(Some(themes.clone()));
        srv.spawn(tx).unwrap();
        // Herda de um tema do usuário e escolhe só letras em [motion].
        write_test_theme(
            &d,
            "base = \"meu\"\ntitle = \"Em teste\"\n[palette]\naccent = \"#30a46c\"\n[motion]\npack = \"b\"\n",
            0o600,
        );
        assert_eq!(send(&sock, "test-theme").unwrap(), "ok");
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(DaemonEvent::ThemeTest(theme, preferences)) => {
                assert_eq!(preferences, None, "arquivo sem preferências");
                assert_eq!(theme.title, "Em teste");
                assert_eq!(theme.palette.accent.to_string(), "#30a46c");
                assert_eq!(
                    theme.motion.letters(),
                    toolbox_core::theme::MotionLetters::all(toolbox_core::theme::VariantLetter::B)
                );
                let jelly = toolbox_radial::builtin_catalog()
                    .resolve("jellykit")
                    .unwrap();
                assert_eq!(
                    theme.motion.variants, jelly.motion.variants,
                    "versões da origem"
                );
            }
            other => panic!("esperava o tema em teste, veio {other:?}"),
        }
        // Lido, o arquivo some: outro pedido não reabre o último tema testado.
        assert!(!d.join(TEST_THEME_FILE).exists());
        let reply = send(&sock, "test-theme").unwrap();
        assert!(reply.contains("nenhum tema em teste"), "{reply}");
        assert!(rx.try_recv().is_err());
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn test_theme_carries_the_preferences_being_edited() {
        let d = scratch("theme-prefs");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        srv.spawn(tx).unwrap();
        let prefs = toolbox_core::Config {
            motion_speed: 0.5,
            menu_backdrop: toolbox_core::theme::BackdropMode::Pilulas,
            respect_reduced_motion: false,
            ..Default::default()
        }
        .motion_preferences();
        let file = toolbox_core::config::join_test_theme(
            "base = \"toolbox\"\ntitle = \"Em teste\"\n",
            &prefs,
        )
        .unwrap();
        write_test_theme(&d, &file, 0o600);
        assert_eq!(send(&sock, "test-theme").unwrap(), "ok");
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(DaemonEvent::ThemeTest(theme, preferences)) => {
                assert_eq!(theme.title, "Em teste");
                assert_eq!(preferences, Some(prefs));
            }
            other => panic!("esperava o tema em teste, veio {other:?}"),
        }
        // Preferências inválidas: recusado antes do laço.
        write_test_theme(
            &d,
            "base = \"toolbox\"\n[test_preferences]\nmotion_speed = 9.0\n",
            0o600,
        );
        let reply = send(&sock, "test-theme").unwrap();
        assert!(reply.starts_with("erro: "), "{reply}");
        assert!(rx.try_recv().is_err());
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn test_theme_refuses_unsafe_or_invalid_files_without_reaching_the_loop() {
        let d = scratch("theme-bad");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        srv.spawn(tx).unwrap();
        let refused = |why: &str| {
            let reply = send(&sock, "test-theme").unwrap();
            assert!(reply.starts_with("erro: "), "{why}: {reply}");
            assert!(rx.try_recv().is_err(), "{why}: nada chega ao laço");
            reply
        };
        // Sem arquivo.
        assert!(refused("ausente").contains("nenhum tema em teste"));
        // Legível por outros.
        write_test_theme(&d, "base = \"toolbox\"\n", 0o644);
        assert!(refused("0644").contains("0600"));
        // Link simbólico para um tema válido: o O_NOFOLLOW recusa.
        let real = d.join("real.toml");
        std::fs::write(&real, "base = \"toolbox\"\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_file(d.join(TEST_THEME_FILE));
        std::os::unix::fs::symlink(&real, d.join(TEST_THEME_FILE)).unwrap();
        refused("link");
        // Grande demais.
        let big = format!("# {}\n", "x".repeat(MAX_TEST_THEME_BYTES as usize));
        write_test_theme(&d, &big, 0o600);
        assert!(refused("grande").contains("KiB"));
        // Tema do usuário com versões próprias: regra da Task 1.
        write_test_theme(
            &d,
            "base = \"jellykit\"\n[[motion.variant]]\nname = \"x\"\n",
            0o600,
        );
        assert!(refused("versões").contains("tema inválido"));
        // Base desconhecida, TOML quebrado e token inválido.
        write_test_theme(&d, "base = \"nao-existe\"\n", 0o600);
        refused("base");
        write_test_theme(&d, "base = = 1", 0o600);
        refused("toml");
        write_test_theme(&d, "[motion]\npack = \"e\"\n", 0o600);
        refused("letra");
        // Depois de tudo isso, um válido passa.
        write_test_theme(&d, "base = \"toolbox\"\n", 0o600);
        assert_eq!(send(&sock, "test-theme").unwrap(), "ok");
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(DaemonEvent::ThemeTest(..))
        ));
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn test_theme_with_open_menu_answers_an_error() {
        let d = scratch("theme-busy");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let menu_open = Arc::new(AtomicBool::new(true));
        let mut srv = Server::bind(&sock)
            .unwrap()
            .with_menu_flag(menu_open.clone());
        srv.spawn(tx).unwrap();
        write_test_theme(&d, "base = \"toolbox\"\n", 0o600);
        assert_eq!(
            send(&sock, "test-theme").unwrap(),
            format!("erro: {MENU_ALREADY_OPEN}")
        );
        assert!(rx.try_recv().is_err(), "nada chega ao laço");
        // Mesmo recusado, o pedido consumiu o arquivo.
        assert!(!d.join(TEST_THEME_FILE).exists());
        // O laço fechou o menu: o próximo teste passa.
        menu_open.store(false, Ordering::Release);
        write_test_theme(&d, "base = \"toolbox\"\n", 0o600);
        assert_eq!(send(&sock, "test-theme").unwrap(), "ok");
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(DaemonEvent::ThemeTest(..))
        ));
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_overlay_menu_and_test_theme_answer_an_error() {
        let d = scratch("no-overlay");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let overlay = Arc::new(AtomicBool::new(false));
        let mut srv = Server::bind(&sock)
            .unwrap()
            .with_overlay_flag(overlay.clone());
        srv.spawn(tx).unwrap();
        let unavailable = format!("erro: {OVERLAY_UNAVAILABLE}");
        assert_eq!(send(&sock, "menu").unwrap(), unavailable);
        write_test_theme(&d, "base = \"toolbox\"\n", 0o600);
        assert_eq!(send(&sock, "test-theme").unwrap(), unavailable);
        assert!(
            !d.join(TEST_THEME_FILE).exists(),
            "o pedido consumiu o arquivo"
        );
        assert!(rx.try_recv().is_err(), "nada chega ao laço");
        // Os outros comandos seguem normais.
        assert_eq!(send(&sock, "pause").unwrap(), "ok");
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(DaemonEvent::Ctl(CtlCommand::Pause))
        ));
        overlay.store(true, Ordering::Release);
        assert_eq!(send(&sock, "menu").unwrap(), "ok");
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(DaemonEvent::Ctl(CtlCommand::OpenMenu))
        ));
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn test_theme_never_replaces_a_user_theme_with_the_same_name() {
        let d = scratch("theme-name");
        let sock = d.join("toolbox.sock");
        let themes = d.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        // O usuário tem um tema com o nome que a IPC usaria, e outro que herda dele.
        std::fs::write(
            themes.join(format!("{TEST_THEME_NAME}.toml")),
            "base = \"jellykit\"\ntitle = \"Do usuário\"\n[palette]\naccent = \"#123456\"\n",
        )
        .unwrap();
        std::fs::write(
            themes.join("filho.toml"),
            format!("base = \"{TEST_THEME_NAME}\"\ntitle = \"Filho\"\n"),
        )
        .unwrap();
        let mut catalog = toolbox_radial::builtin_catalog();
        assert!(crate::settings::load_user_themes(&themes, &mut catalog).is_empty());
        let name = test_theme_name(&catalog);
        assert!(!catalog.contains(&name), "{name}");
        assert!(toolbox_core::theme::is_valid_theme_name(&name), "{name}");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock)
            .unwrap()
            .with_themes_dir(Some(themes.clone()));
        srv.spawn(tx).unwrap();
        // O tema em teste herda do tema do usuário (antes, substituía e virava ciclo).
        write_test_theme(
            &d,
            &format!("base = \"{TEST_THEME_NAME}\"\ntitle = \"Em teste\"\n"),
            0o600,
        );
        assert_eq!(send(&sock, "test-theme").unwrap(), "ok");
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(DaemonEvent::ThemeTest(theme, _)) => {
                assert_eq!(theme.title, "Em teste");
                assert_eq!(theme.palette.accent.to_string(), "#123456");
            }
            other => panic!("esperava o tema em teste, veio {other:?}"),
        }
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn oversized_line_is_cut_and_refused() {
        let d = scratch("big");
        let sock = d.join("toolbox.sock");
        let (tx, rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        srv.spawn(tx).unwrap();
        let mut s = UnixStream::connect(&sock).unwrap();
        s.write_all("p".repeat(1000).as_bytes()).unwrap();
        s.write_all(b"\n").unwrap();
        let mut reply = String::new();
        // O servidor lê só até MAX_LINE+1 bytes e recusa; fechar com o resto não lido faz o
        // kernel responder ECONNRESET a este cliente. Os dois desfechos são recusa.
        match s.read_to_string(&mut reply) {
            Ok(_) => assert!(reply.starts_with("erro: "), "{reply}"),
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::ConnectionReset),
        }
        assert!(rx.try_recv().is_err());
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    // ---- Estúdio: studio-copy (Task 11) ----
    use std::sync::Mutex;

    fn studio_server(name: &str) -> (PathBuf, Server, Arc<Mutex<Vec<String>>>) {
        let d = scratch(name);
        let sock = d.join("toolbox.sock");
        let (tx, _rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        let copied: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = copied.clone();
        let _ = srv
            .studio_copy_slot()
            .set(StudioCopy(Arc::new(move |t: &str| {
                seen.lock().unwrap().push(t.to_owned());
                Ok(())
            })));
        srv.spawn(tx).unwrap();
        std::mem::forget(_rx);
        (sock, srv, copied)
    }

    fn studio_send(sock: &Path, header: &str, body: &[u8]) -> String {
        let mut s = UnixStream::connect(sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(header.as_bytes()).unwrap();
        let _ = s.write_all(body);
        let mut reply = String::new();
        let _ = BufReader::new(s).read_line(&mut reply);
        reply.trim().to_owned()
    }

    #[test]
    fn ipc_studio_copy_accepts_declared_length() {
        let (sock, srv, copied) = studio_server("studio-ok");
        let text = "Maçã\nbanana ✓";
        let reply = studio_send(
            &sock,
            &format!("studio-copy {}\n", text.len()),
            text.as_bytes(),
        );
        assert_eq!(reply, "ok");
        assert_eq!(copied.lock().unwrap().as_slice(), [text]);
        // Corpo maior que o pedaço de leitura da linha (vários KiB) também chega inteiro.
        let big = "x".repeat(300_000);
        let reply = studio_send(
            &sock,
            &format!("studio-copy {}\n", big.len()),
            big.as_bytes(),
        );
        assert_eq!(reply, "ok");
        assert_eq!(copied.lock().unwrap()[1].len(), 300_000);
        drop(srv);
    }

    #[test]
    fn ipc_studio_copy_rejects_over_limit_without_reading_body() {
        let (sock, srv, copied) = studio_server("studio-big");
        let reply = studio_send(
            &sock,
            &format!("studio-copy {}\n", MAX_STUDIO_COPY + 1),
            b"",
        );
        assert!(reply.starts_with("erro: texto maior"), "{reply}");
        let reply = studio_send(&sock, "studio-copy abc\n", b"");
        assert!(reply.starts_with("erro: "), "{reply}");
        let reply = studio_send(&sock, "studio-copy 2\n", &[0xff, 0xfe]);
        assert_eq!(reply, "erro: o texto não é UTF-8");
        assert!(copied.lock().unwrap().is_empty());
        drop(srv);
    }

    #[test]
    fn studio_copy_without_clipboard_says_so() {
        let d = scratch("studio-noclip");
        let sock = d.join("toolbox.sock");
        let (tx, _rx) = channel();
        let mut srv = Server::bind(&sock).unwrap();
        srv.spawn(tx).unwrap();
        let reply = studio_send(&sock, "studio-copy 2\n", b"oi");
        assert_eq!(reply, "erro: clipboard indisponível");
        drop(srv);
        drop(_rx);
    }
}
