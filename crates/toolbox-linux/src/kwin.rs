//! Ponte KWin persistente, sem polling nem coleta de títulos de janela.
//!
//! - Cada instância gera um token aleatório, gravado no script (memfd) antes de
//!   carregá-lo; `Report` só aceita mensagens do dono atual de `org.kde.KWin`
//!   **e** com o token certo.
//! - O nome do plugin atual fica em `$XDG_RUNTIME_DIR/toolbox-kwin.state` (0600).
//!   Na partida, um plugin anterior que tenha sobrado (daemon morto junto com o
//!   guardião) é descarregado.
//! - Uma tarefa no executor do zbus observa `NameOwnerChanged` de `org.kde.KWin`:
//!   se o KWin reiniciar, o script é recarregado e o daemon recebe um
//!   `IntegrationError` informativo.
//! - O guardião bloqueia num pipe e executa `/usr/bin/busctl` para descarregar o
//!   script quando o dono morre (EOF). No desligamento limpo ele recebe um byte e
//!   sai sem rodar o busctl. Não depende de opções adicionais no executável do
//!   daemon. Cada instância usa um nome de script único: um guardião atrasado
//!   nunca descarrega o script de um daemon novo.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_lite::{StreamExt, future};
use serde::Deserialize;
use toolbox_core::action::WINDOW_ID_MAX;
use toolbox_core::window_switcher::{OpenWindow, mru_order_windows};
use toolbox_core::{DaemonEvent, WindowInfo};
use zbus::blocking::{Connection, connection::Builder};
use zbus::fdo::{RequestNameFlags, RequestNameReply};

use crate::keyboard::HOLD_LIMIT;

const SERVICE: &str = "dev.toolbox.Kwin";
const OBJECT: &str = "/dev/toolbox/Kwin";
const KWIN: &str = "org.kde.KWin";
const SCRIPT: &str = include_str!("kwin_script.js");
const TOKEN_PLACEHOLDER: &str = "__TOOLBOX_TOKEN__";
const PLUGIN_PREFIX: &str = "toolbox-kwin-";
const STATE_FILE: &str = "toolbox-kwin.state";
const CALL_TIMEOUT: Duration = Duration::from_secs(3);
/// Margem para o seletor ativar a janela depois da soltura. Conferida só no evento, sem timer.
const BRING_WINDOW: Duration = Duration::from_millis(350);
/// O busctl do guardião tem `--timeout=3s`; a espera tem uma margem sobre isso.
const GUARDIAN_WAIT: Duration = Duration::from_secs(4);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    token: String,
    /// A mensagem é da ativação de uma janela que pode mudar de monitor.
    #[serde(default)]
    activated: bool,
    window_id: Option<String>,
    app_id: String,
    pid: Option<u32>,
    fullscreen: bool,
    output: Option<String>,
}

/// Devolve o token recebido, se é uma ativação, e a janela validada.
fn parse_window(payload: &str) -> io::Result<(String, bool, WindowInfo, Option<String>)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "mensagem KWin inválida");
    if payload.len() > 8192 {
        return Err(invalid());
    }
    let value: Payload = serde_json::from_str(payload).map_err(|_| invalid())?;
    if value.token.len() > 128
        || value.app_id.len() > 1024
        || value.app_id.chars().any(char::is_control)
        || value
            .window_id
            .as_deref()
            .is_some_and(|id| !valid_window_id(id))
        || value
            .output
            .as_ref()
            .is_some_and(|s| s.len() > 256 || s.chars().any(char::is_control))
    {
        return Err(invalid());
    }
    Ok((
        value.token,
        value.activated,
        WindowInfo {
            app_id: value.app_id,
            pid: value.pid.filter(|pid| *pid != 0),
            window_id: value.window_id.clone(),
            fullscreen: value.fullscreen,
            output: value.output.filter(|output| !output.is_empty()),
        },
        value.window_id,
    ))
}

/// Comparação sem saída antecipada no conteúdo (o tamanho do token é público).
fn token_matches(received: &str, expected: &str) -> bool {
    received.len() == expected.len()
        && received
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

fn random_token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: buffer da pilha com `bytes.len()` bytes graváveis; flags 0.
    let read = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if read != bytes.len() as isize {
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn render_script(token: &str) -> String {
    SCRIPT.replacen(TOKEN_PLACEHOLDER, token, 1)
}

#[derive(Debug)]
struct WindowSwitch {
    until: Instant,
    held: bool,
}

#[derive(Debug)]
struct RadialMove {
    ticket: u64,
    until: Instant,
}

#[derive(Debug, Default)]
struct WindowMoves {
    switch: Option<WindowSwitch>,
    radial: HashMap<String, RadialMove>,
}

#[derive(Debug, Default)]
struct KwinOwner {
    name: String,
    /// Espelho dos IDs e da ordem observada pelo script, sem dados das janelas.
    mru: Arc<HashMap<String, u64>>,
}

#[derive(Debug)]
struct Bridge {
    tx: Sender<DaemonEvent>,
    /// Nome único do KWin atual; muda quando o KWin reinicia.
    kwin_owner: Arc<Mutex<KwinOwner>>,
    token: String,
    window_moves: Arc<Mutex<WindowMoves>>,
    /// Respostas pendentes de consultas sob demanda (Task 12: listar/ativar janelas).
    replies: PendingReplies,
}

fn integration_error(tx: &Sender<DaemonEvent>, message: &'static str) {
    tracing::warn!(source = "kwin", message);
    let _ = tx.send(DaemonEvent::IntegrationError {
        source: "kwin",
        message: message.into(),
    });
}

/// Invalida a janela em cache sem deixar um relatório em trânsito do dono antigo repô-la.
fn clear_active_window(
    owner: &Mutex<KwinOwner>,
    window_moves: &Mutex<WindowMoves>,
    tx: &Sender<DaemonEvent>,
) {
    let mut current = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *current = KwinOwner::default();
    if let Ok(mut pending) = window_moves.lock() {
        *pending = WindowMoves::default();
    }
    let _ = tx.send(DaemonEvent::ActiveWindow(WindowInfo::default()));
}

// D-Bus entrega as mensagens do KWin em ordem. Aplica cada evento antes da próxima
// resposta de listagem, mesmo quando ativação, fechamento e consulta se sucedem.
#[zbus::interface(name = "dev.toolbox.Kwin", spawn = false)]
impl Bridge {
    /// Responde `true` quando o script deve levar a janela ativada ao monitor do mouse.
    fn report(
        &self,
        payload: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<bool> {
        // A mesma trava ordena o envio do relatório e a invalidação pelo observador.
        let owner = self
            .kwin_owner
            .lock()
            .map_err(|_| zbus::fdo::Error::Failed("estado do dono do KWin indisponível".into()))?;
        if owner.name.is_empty() || header.sender().map(|s| s.as_str()) != Some(owner.name.as_str())
        {
            return Err(zbus::fdo::Error::AccessDenied(
                "remetente não é o KWin".into(),
            ));
        }
        match parse_window(payload) {
            Ok((token, ..)) if !token_matches(&token, &self.token) => {
                tracing::warn!(source = "kwin", "mensagem com token inválido recusada");
                Err(zbus::fdo::Error::AccessDenied("token inválido".into()))
            }
            Ok((_, activated, window, window_id)) => {
                let bring = activated
                    && self.window_moves.lock().is_ok_and(|mut pending| {
                        let now = Instant::now();
                        if window_id
                            .as_deref()
                            .and_then(|id| pending.radial.remove(id))
                            .is_some_and(|request| now < request.until)
                        {
                            tracing::debug!("ativação radial recebida para troca de monitor");
                            return true;
                        }
                        let Some(request) = pending.switch.take() else {
                            return false;
                        };
                        let valid = now < request.until;
                        tracing::debug!(
                            segurado = request.held,
                            aceito = valid,
                            "ativação recebida para troca de monitor"
                        );
                        valid
                    });
                self.tx
                    .send(DaemonEvent::ActiveWindow(window))
                    .map_err(|_| zbus::fdo::Error::Failed("canal de eventos encerrado".into()))?;
                Ok(bring)
            }
            Err(_) => {
                integration_error(&self.tx, "mensagem de janela inválida");
                Err(zbus::fdo::Error::InvalidArgs("mensagem inválida".into()))
            }
        }
    }

    /// Recebe uma posição na cadeia observada pelo script. Zero remove a janela fechada.
    fn mru_update(
        &self,
        token: &str,
        id: &str,
        rank: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let mut owner = self
            .kwin_owner
            .lock()
            .map_err(|_| zbus::fdo::Error::Failed("estado do dono do KWin indisponível".into()))?;
        if owner.name.is_empty()
            || header.sender().map(|sender| sender.as_str()) != Some(owner.name.as_str())
            || !token_matches(token, &self.token)
        {
            return Err(zbus::fdo::Error::AccessDenied(
                "mensagem do KWin não autorizada".into(),
            ));
        }
        let invalid = || zbus::fdo::Error::InvalidArgs("posição de foco inválida".into());
        if !valid_window_id(id) || rank.len() > 20 {
            return Err(invalid());
        }
        let rank: u64 = rank.parse().map_err(|_| invalid())?;
        let mru = Arc::make_mut(&mut owner.mru);
        if rank == 0 {
            mru.remove(id);
        } else {
            mru.insert(id.to_owned(), rank);
        }
        Ok(())
    }

    // ---- Leva 3b, Task 12: resposta de scripts sob demanda (listar/ativar janelas) ----
    fn reply(
        &self,
        payload: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        // Mesma trava de `report`: ordena a checagem do dono e a entrega da resposta.
        let owner = self
            .kwin_owner
            .lock()
            .map_err(|_| zbus::fdo::Error::Failed("estado do dono do KWin indisponível".into()))?;
        if owner.name.is_empty() || header.sender().map(|s| s.as_str()) != Some(owner.name.as_str())
        {
            return Err(zbus::fdo::Error::AccessDenied(
                "remetente não é o KWin".into(),
            ));
        }
        let (token, req_id) = parse_reply_envelope(payload)
            .map_err(|_| zbus::fdo::Error::InvalidArgs("resposta inválida".into()))?;
        if !token_matches(&token, &self.token) {
            tracing::warn!(source = "kwin", "resposta com token inválido recusada");
            return Err(zbus::fdo::Error::AccessDenied("token inválido".into()));
        }
        let sender = self
            .replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&req_id);
        if let Some(sender) = sender {
            let _ = sender.send(WindowReply {
                payload: payload.to_owned(),
                mru: Arc::clone(&owner.mru),
            });
        }
        drop(owner);
        Ok(())
    }
}

async fn kwin_proxy<'a>(
    connection: &'a zbus::Connection,
    path: &'a str,
    interface: &'a str,
) -> zbus::Result<zbus::Proxy<'a>> {
    zbus::proxy::Builder::new(connection)
        .destination(KWIN)?
        .path(path)?
        .interface(interface)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
}

async fn load_script(connection: &zbus::Connection, path: &str, plugin: &str) -> zbus::Result<()> {
    let scripting = kwin_proxy(connection, "/Scripting", "org.kde.kwin.Scripting").await?;
    let id: i32 = scripting.call("loadScript", &(path, plugin)).await?;
    if id < 0 {
        return Err(zbus::Error::Failure("KWin recusou o script".into()));
    }
    let object = format!("/Scripting/Script{id}");
    let script = kwin_proxy(connection, &object, "org.kde.kwin.Script").await?;
    script.call::<_, _, ()>("run", &()).await
}

async fn unload_script(connection: &zbus::Connection, plugin: &str) -> zbus::Result<bool> {
    kwin_proxy(connection, "/Scripting", "org.kde.kwin.Scripting")
        .await?
        .call("unloadScript", &(plugin,))
        .await
}

/// Recarrega o script quando o KWin troca de dono (reinício); sem polling.
async fn watch_kwin(
    connection: zbus::Connection,
    owner: Arc<Mutex<KwinOwner>>,
    window_moves: Arc<Mutex<WindowMoves>>,
    path: String,
    plugin: String,
    tx: Sender<DaemonEvent>,
) {
    let changes = async {
        let bus = zbus::fdo::DBusProxy::new(&connection).await?;
        bus.receive_name_owner_changed_with_args(&[(0, KWIN)]).await
    };
    let Ok(mut changes) = changes.await else {
        clear_active_window(&owner, &window_moves, &tx);
        integration_error(&tx, "não foi possível observar reinícios do KWin");
        return;
    };
    while let Some(signal) = changes.next().await {
        let Ok(args) = signal.args() else {
            continue;
        };
        if args.old_owner().is_some() || args.new_owner().is_none() {
            clear_active_window(&owner, &window_moves, &tx);
        }
        let message = match args.new_owner().as_ref() {
            None => "KWin saiu; a ponte aguarda o reinício",
            Some(new_owner) => {
                owner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .name = new_owner.to_string();
                match load_script(&connection, &path, &plugin).await {
                    Ok(()) => "KWin reiniciado; script da ponte recarregado",
                    Err(_) => {
                        clear_active_window(&owner, &window_moves, &tx);
                        "KWin reiniciado; falha ao recarregar o script da ponte"
                    }
                }
            }
        };
        integration_error(&tx, message);
    }
    clear_active_window(&owner, &window_moves, &tx);
}

fn bus_error(error: zbus::Error) -> io::Error {
    // Não propaga o corpo de respostas D-Bus, que pode conter dados de terceiros.
    let kind = if matches!(error, zbus::Error::NameTaken) {
        io::ErrorKind::AddrInUse
    } else {
        io::ErrorKind::ConnectionAborted
    };
    io::Error::new(kind, "falha na comunicação com o KWin")
}

fn state_path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    dir.is_absolute().then(|| dir.join(STATE_FILE))
}

fn valid_plugin(name: &str) -> bool {
    name.len() <= 128
        && name.strip_prefix(PLUGIN_PREFIX).is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-')
        })
}

/// Plugin gravado por uma instância anterior; conteúdo inesperado é ignorado.
fn read_state(path: &Path) -> Option<String> {
    let mut text = String::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?
        .take(256)
        .read_to_string(&mut text)
        .ok()?;
    let name = text.trim();
    valid_plugin(name).then(|| name.to_owned())
}

fn write_state(path: &Path, plugin: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    // Um arquivo pré-existente mantém o modo antigo: força 0600.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(format!("{plugin}\n").as_bytes())
}

/// Apaga o estado só se ainda for o nosso (outra instância pode tê-lo trocado).
fn clear_state(path: &Path, plugin: &str) {
    if read_state(path).as_deref() == Some(plugin) {
        let _ = fs::remove_file(path);
    }
}

/// Mantém um único script e seu serviço de sessão; descarrega o script no Drop.
#[derive(Debug)]
pub struct KwinHandle {
    connection: Connection,
    plugin: String,
    _script: File,
    guardian: Option<Guardian>,
    tx: Sender<DaemonEvent>,
    state: Option<PathBuf>,
    watcher: Option<zbus::Task<()>>,
    window_moves: Arc<Mutex<WindowMoves>>,
    /// Token e mapa de respostas das operações sob demanda (Task 12).
    token: String,
    replies: PendingReplies,
}

impl KwinHandle {
    /// Publica a janela inicial e suas mudanças pelo canal compartilhado.
    pub fn spawn(tx: Sender<DaemonEvent>) -> io::Result<Self> {
        let result = Builder::session()
            .and_then(|builder| builder.method_timeout(CALL_TIMEOUT).build())
            .map_err(bus_error)
            .and_then(|connection| Self::start(connection, tx.clone(), state_path()));
        if result.is_err() {
            integration_error(&tx, "não foi possível iniciar a ponte KWin");
        }
        result
    }

    fn start(
        connection: Connection,
        tx: Sender<DaemonEvent>,
        state: Option<PathBuf>,
    ) -> io::Result<Self> {
        // A interface é registrada antes de pedir o nome (o zbus avisa no caso contrário: uma
        // chamada pode chegar entre os dois passos). Até o dono do KWin ser conhecido, o dono
        // vazio recusa toda chamada.
        let token = random_token()?;
        let kwin_owner = Arc::new(Mutex::new(KwinOwner::default()));
        let window_moves = Arc::new(Mutex::new(WindowMoves::default()));
        let replies: PendingReplies = Arc::new(Mutex::new(HashMap::new()));
        connection
            .object_server()
            .at(
                OBJECT,
                Bridge {
                    tx: tx.clone(),
                    kwin_owner: Arc::clone(&kwin_owner),
                    token: token.clone(),
                    window_moves: Arc::clone(&window_moves),
                    replies: Arc::clone(&replies),
                },
            )
            .map_err(bus_error)?;
        let ownership = connection
            .request_name_with_flags(SERVICE, RequestNameFlags::DoNotQueue.into())
            .map_err(bus_error)?;
        if ownership != RequestNameReply::PrimaryOwner {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "ponte KWin já iniciada",
            ));
        }
        let bus = zbus::blocking::fdo::DBusProxy::new(&connection).map_err(bus_error)?;
        let owner = bus
            .get_name_owner(KWIN.try_into().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "nome D-Bus interno inválido")
            })?)
            .map_err(|_| io::Error::new(io::ErrorKind::NotConnected, "KWin indisponível"))?
            .to_string();
        kwin_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .name = owner;
        // Somos o único dono de SERVICE: um plugin registrado no estado é sobra
        // de uma instância morta (inclusive com o guardião morto junto).
        if let Some(previous) = state.as_deref().and_then(read_state) {
            match future::block_on(unload_script(connection.inner(), &previous)) {
                Ok(true) => tracing::info!(source = "kwin", "script KWin anterior descarregado"),
                Ok(false) => {}
                Err(_) => tracing::warn!(source = "kwin", "falha ao descarregar script anterior"),
            }
        }

        let mut script = script_file()?;
        script.write_all(render_script(&token).as_bytes())?;
        script.rewind()?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let plugin = format!("{PLUGIN_PREFIX}{}-{nonce}", std::process::id());
        // Gravado antes de carregar: uma morte entre load e write não deixa sobra.
        if let Some(path) = state.as_deref()
            && write_state(path, &plugin).is_err()
        {
            integration_error(&tx, "não foi possível gravar o estado da ponte KWin");
        }
        let guardian = Guardian::spawn(&plugin)?;
        // A partir daqui todo erro passa pelo Drop, inclusive falha de load/run.
        let mut handle = Self {
            connection,
            plugin,
            _script: script,
            guardian: Some(guardian),
            tx,
            state,
            watcher: None,
            window_moves,
            token,
            replies,
        };
        let path = format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            handle._script.as_raw_fd()
        );
        let inner = handle.connection.inner().clone();
        future::block_on(load_script(&inner, &path, &handle.plugin)).map_err(bus_error)?;
        handle.watcher = Some(inner.executor().spawn(
            watch_kwin(
                inner.clone(),
                kwin_owner,
                Arc::clone(&handle.window_moves),
                path,
                handle.plugin.clone(),
                handle.tx.clone(),
            ),
            "toolbox-kwin-watch",
        ));
        Ok(handle)
    }

    /// Arma antes da injeção: o TabBox também confirma por clique com o Alt ainda segurado.
    pub fn begin_window_switch(&self) {
        if let Ok(mut pending) = self.window_moves.lock() {
            pending.switch = Some(WindowSwitch {
                until: Instant::now() + HOLD_LIMIT,
                held: true,
            });
            tracing::debug!("pedido de troca de monitor armado");
        }
    }

    /// A roda renova o prazo do teclado virtual. Um pedido já consumido continua encerrado.
    pub fn refresh_window_switch(&self) {
        self.update_window_switch(true, HOLD_LIMIT);
    }

    /// Mantém apenas a margem para o Alt solto confirmar a escolha, sem rearmar após um clique.
    pub fn finish_window_switch(&self) {
        self.update_window_switch(false, BRING_WINDOW);
    }

    fn update_window_switch(&self, held: bool, duration: Duration) {
        if let Ok(mut pending) = self.window_moves.lock() {
            let pending = &mut pending.switch;
            let now = Instant::now();
            if pending.as_ref().is_some_and(|r| now >= r.until) {
                *pending = None;
            }
            if let Some(request) = pending.as_mut().filter(|r| r.held) {
                request.until = now + duration;
                request.held = held;
            }
            tracing::debug!(
                segurado = held,
                pendente = pending.is_some(),
                "prazo da troca de monitor atualizado"
            );
        }
    }

    pub fn cancel_window_switch(&self) {
        if let Ok(mut pending) = self.window_moves.lock() {
            pending.switch = None;
        }
    }
}

impl Drop for KwinHandle {
    fn drop(&mut self) {
        // Cancela a observação antes: não recarrega um script que vamos descarregar.
        drop(self.watcher.take());
        match future::block_on(unload_script(self.connection.inner(), &self.plugin)) {
            Ok(_) => {
                if let Some(guardian) = self.guardian.as_mut() {
                    guardian.disarm();
                }
                if let Some(path) = self.state.as_deref() {
                    clear_state(path, &self.plugin);
                }
            }
            // EOF no pipe aciona o guardião, que tenta de novo pelo busctl.
            Err(_) => integration_error(&self.tx, "falha ao descarregar o script KWin"),
        }
        drop(self.guardian.take());
    }
}

fn script_file() -> io::Result<File> {
    // SAFETY: nome C estático válido; um fd retornado com sucesso é possuído
    // somente pelo File. memfd não cria arquivo persistente na configuração.
    let fd = unsafe { libc::memfd_create(c"toolbox-kwin.js".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd é novo e válido; transfere sua única posse ao File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: array com duas posições graváveis; CLOEXEC evita herança nas ações.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: ambos são descritores novos, distintos e de posse exclusiva.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn high_fd(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: duplica um fd vivo; >= 10 evita sobreposição com os fds 3 e 4
    // usados pelo filho. O novo descritor não é herdado após exec.
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    if duplicate < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fcntl retornou descritor novo, possuído apenas por este valor.
    Ok(unsafe { OwnedFd::from_raw_fd(duplicate) })
}

/// Recolhe o filho `pid` esperando no máximo `limit` (pidfd + poll, sem laço
/// periódico); se ainda estiver vivo, SIGKILL e espera final.
fn reap_with_deadline(pid: libc::pid_t, limit: Duration) {
    // SAFETY: pid de um filho nosso ainda não recolhido; sem acesso a memória.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    if raw >= 0 {
        // SAFETY: pidfd_open devolveu um descritor novo e exclusivo.
        let fd = unsafe { OwnedFd::from_raw_fd(raw as RawFd) };
        let deadline = Instant::now() + limit;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let mut poll = libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let millis = remaining.as_millis().min(i32::MAX as u128) as i32;
            // SAFETY: um pollfd válido e prazo finito.
            let result = unsafe { libc::poll(&mut poll, 1, millis) };
            if result >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break;
            }
        }
    }
    // SAFETY: consulta não bloqueante do nosso filho.
    if unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) } != 0 {
        return;
    }
    // SAFETY: o filho ainda não foi recolhido, então o pid não foi reutilizado.
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
    loop {
        // SAFETY: recolhe somente o filho criado por este guardião.
        let result = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        if result >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
}

#[derive(Debug)]
struct Guardian {
    lease: Option<OwnedFd>,
    pid: libc::pid_t,
    /// Desligamento limpo: avisa por byte para o guardião sair sem busctl.
    disarmed: bool,
}

impl Guardian {
    fn spawn(plugin: &str) -> io::Result<Self> {
        // O helper de sistema é executado sem shell e tem timeout próprio.
        File::open("/usr/bin/busctl")?;
        let (read, write) = pipe()?;
        let (ready_read, ready_write) = pipe()?;
        let child_read = high_fd(read.as_raw_fd())?;
        let child_ready = high_fd(ready_write.as_raw_fd())?;
        let null = File::options().read(true).write(true).open("/dev/null")?;
        let plugin =
            CString::new(plugin).map_err(|_| io::Error::other("nome de script inválido"))?;
        let args = [
            c"busctl".as_ptr(),
            c"--user".as_ptr(),
            c"--timeout=3s".as_ptr(),
            c"call".as_ptr(),
            c"org.kde.KWin".as_ptr(),
            c"/Scripting".as_ptr(),
            c"org.kde.kwin.Scripting".as_ptr(),
            c"unloadScript".as_ptr(),
            c"s".as_ptr(),
            plugin.as_ptr(),
            std::ptr::null(),
        ];
        // SAFETY: no filho só há syscalls async-signal-safe e execv/_exit.
        // Não executa alocadores, destructors Rust ou código zbus depois do fork.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            // SAFETY: fds estão vivos e args contém ponteiros C válidos no filho.
            unsafe {
                guardian_child(
                    child_read.as_raw_fd(),
                    child_ready.as_raw_fd(),
                    null.as_raw_fd(),
                    args.as_ptr(),
                )
            }
        }
        drop((read, ready_write, child_read, child_ready, null));
        let mut guard = Self {
            lease: Some(write),
            pid,
            disarmed: false,
        };
        let mut poll = libc::pollfd {
            fd: ready_read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // Em falha daqui em diante, nada foi carregado: o guardião sai sem busctl.
        guard.disarm();
        // SAFETY: um pollfd válido e timeout finito; não há polling periódico.
        if unsafe { libc::poll(&mut poll, 1, 3000) } <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "guardião KWin não respondeu",
            ));
        }
        let mut ready = File::from(ready_read);
        let mut byte = [0];
        ready.read_exact(&mut byte)?;
        if byte != [1] {
            return Err(io::Error::other("guardião KWin indisponível"));
        }
        guard.disarmed = false;
        Ok(guard)
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }
}

// O filho fecha todos os fds herdados do daemon antes de confirmar prontidão.
// Assim não mantém conexões D-Bus, input grab ou a escrita do próprio pipe vivos.
// Um byte recebido = desligamento limpo (sai sem busctl); EOF = dono morreu.
unsafe fn guardian_child(
    read: RawFd,
    ready: RawFd,
    null: RawFd,
    args: *const *const libc::c_char,
) -> ! {
    // SAFETY: apenas syscalls async-signal-safe, argumentos preparados antes do
    // fork e buffers da pilha; nenhuma operação Rust pode alocar ou fazer panic.
    unsafe {
        if libc::setpgid(0, 0) != 0
            || libc::dup2(null, 1) < 0
            || libc::dup2(null, 2) < 0
            || libc::dup2(read, 3) < 0
            || libc::dup2(ready, 4) < 0
            || libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) < 0
            || libc::syscall(libc::SYS_close_range, 5u32, u32::MAX, 0u32) != 0
        {
            libc::_exit(125);
        }
        let mut byte = 1u8;
        if libc::write(4, (&byte as *const u8).cast(), 1) != 1 {
            libc::_exit(125);
        }
        libc::close(4);
        loop {
            let result = libc::read(3, (&mut byte as *mut u8).cast(), 1);
            if result == 1 {
                libc::_exit(0);
            }
            if result == 0 {
                break;
            }
            if result < 0 && *libc::__errno_location() != libc::EINTR {
                libc::_exit(125);
            }
        }
        libc::execv(c"/usr/bin/busctl".as_ptr(), args);
        libc::_exit(127);
    }
}

impl Drop for Guardian {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let mut lease = File::from(lease);
            if self.disarmed {
                // Pipe vazio com buffer livre: a escrita de 1 byte não bloqueia.
                let _ = lease.write_all(&[0]);
            }
        }
        reap_with_deadline(self.pid, GUARDIAN_WAIT);
    }
}

// ---- Leva 3b, Task 12: listar e ativar janelas sob demanda ----
//
// Teste manual no KWin real (somente leitura; não imprime títulos):
//   timeout 15 cargo test -p toolbox-linux kwin::tests::live_list_windows -- --ignored --exact --nocapture

struct WindowReply {
    payload: String,
    mru: Arc<HashMap<String, u64>>,
}

type PendingReplies = Arc<Mutex<HashMap<String, Sender<WindowReply>>>>;

/// Prazo máximo de uma consulta sob demanda de janelas ao KWin (sem travar o daemon).
const WINDOW_OP_TIMEOUT: Duration = Duration::from_millis(1200);
/// Quanto o pedido de fechar espera a janela sumir. Uma janela que pergunta "salvar?" fica
/// aberta: passado o prazo, o seletor segue com a lista como estiver.
const WINDOW_CLOSE_WAIT: Duration = Duration::from_millis(500);
/// Tamanho máximo do JSON devolvido por `list_windows` (até 128 janelas com títulos curtos).
const MAX_WINDOWS_REPLY_BYTES: usize = 128 * 1024;
/// Quantidade máxima de janelas aceitas na resposta.
const MAX_WINDOWS_LIST: usize = 128;

static WINDOW_OP_SEQ: AtomicU64 = AtomicU64::new(1);

const WINDOW_LIST_SCRIPT: &str = r#"// Consulta sob demanda de janelas abertas (Task 12). Não persiste nem faz polling.
const service = "dev.toolbox.Kwin";
const path = "/dev/toolbox/Kwin";
const iface = "dev.toolbox.Kwin";
const token = __TOKEN__;
const reqId = __REQ_ID__;
const out = [];
const seen = new Set();
const active = workspace.activeWindow;
const currentActivity = workspace.currentActivity;

function inCurrentScope(w) {
    const activities = w.activities;
    if (activities && activities.length > 0 && activities.indexOf(currentActivity) === -1) return false;
    const desktops = w.desktops;
    if (w.onAllDesktops === true || !desktops || desktops.length === 0) return true;
    const currentDesktop = w.output && typeof workspace.currentDesktopForScreen === "function"
        ? workspace.currentDesktopForScreen(w.output) : workspace.currentDesktop;
    for (let i = 0; i < desktops.length; i++) {
        if (desktops[i] === currentDesktop) return true;
    }
    return false;
}

function collect(w) {
    if (!w || out.length >= 128 || w.deleted === true) return;
    if (w.normalWindow !== true || w.skipSwitcher === true || w.skipTaskbar === true || w.specialWindow === true) return;
    if (!inCurrentScope(w)) return;
    const id = String(w.internalId || "");
    if (!id || seen.has(id)) return;
    seen.add(id);
    out.push({
        id: id,
        app_id: String(w.resourceClass || ""),
        desktop_file: String(w.desktopFileName || ""),
        title: String(w.caption || "").slice(0, 256),
        minimized: w.minimized === true,
        active: active === w
    });
}
collect(active);
const order = workspace.stackingOrder;
if (order && order.length) {
    for (let i = order.length - 1; i >= 0; i--) collect(order[i]);
}
const all = workspace.windowList();
if (all && all.length) {
    for (let i = 0; i < all.length; i++) collect(all[i]);
}
callDBus(service, path, iface, "Reply", JSON.stringify({token: token, req_id: reqId, windows: out}));
"#;

const WINDOW_ACTIVATE_SCRIPT: &str = r#"// Ativação sob demanda de uma janela pelo internalId (Task 12).
const service = "dev.toolbox.Kwin";
const path = "/dev/toolbox/Kwin";
const iface = "dev.toolbox.Kwin";
const token = __TOKEN__;
const reqId = __REQ_ID__;
const targetId = __TARGET_ID__;
const bringToMouse = __BRING_TO_MOUSE__;
let ok = false;
let deferred = false;
const all = workspace.windowList();
if (all && all.length) {
    for (let i = 0; i < all.length; i++) {
        const w = all[i];
        if (w && String(w.internalId || "") === targetId) {
            const wasActive = workspace.activeWindow === w;
            if (w.minimized) w.minimized = false;
            if (w.desktops && w.desktops.length > 0 && !w.onAllDesktops) {
                const currentDesktop = w.output && typeof workspace.currentDesktopForScreen === "function"
                    ? workspace.currentDesktopForScreen(w.output) : workspace.currentDesktop;
                let onCurrent = false;
                for (let j = 0; j < w.desktops.length; j++) {
                    if (w.desktops[j] === currentDesktop) {
                        onCurrent = true;
                        break;
                    }
                }
                if (!onCurrent) workspace.currentDesktop = w.desktops[0];
            }
            workspace.activeWindow = w;
            if (bringToMouse === true && (w.normalWindow || w.dialog) && w.moveableAcrossScreens) {
                if (wasActive) {
                    // Se já tinha foco, o KWin não emite uma nova ativação.
                    const target = workspace.screenAt(workspace.cursorPos);
                    if (target && w.output !== target) workspace.sendClientToScreen(w, target);
                } else {
                    // A ponte persistente recebe a ativação e acompanha a confirmação da saída.
                    deferred = true;
                }
            }
            ok = true;
            break;
        }
    }
}
callDBus(service, path, iface, "Reply", JSON.stringify({token: token, req_id: reqId, ok: ok, deferred: deferred}));
"#;

const WINDOW_CLOSE_SCRIPT: &str = r#"// Pedido normal de fechar uma janela pelo internalId (como o X da barra de título).
const service = "dev.toolbox.Kwin";
const path = "/dev/toolbox/Kwin";
const iface = "dev.toolbox.Kwin";
const token = __TOKEN__;
const reqId = __REQ_ID__;
const targetId = __TARGET_ID__;
function reply(ok) {
    callDBus(service, path, iface, "Reply", JSON.stringify({token: token, req_id: reqId, ok: ok}));
}
let target = null;
const all = workspace.windowList();
if (all && all.length) {
    for (let i = 0; i < all.length; i++) {
        const w = all[i];
        if (w && String(w.internalId || "") === targetId) {
            target = w;
            break;
        }
    }
}
if (target === null) {
    reply(false);
} else {
    // Só responde quando a janela some. Se ela perguntar "salvar?", o daemon desiste no prazo
    // e descarrega este script, o que desliga a conexão.
    workspace.windowRemoved.connect(function (w) {
        if (w === target) reply(true);
    });
    target.closeWindow();
}
"#;

/// Desfecho do pedido de fechar uma janela ([`KwinHandle::close_window`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowClose {
    /// A janela fechou dentro do prazo.
    Closed,
    /// Sem confirmação no prazo: a janela pode estar perguntando "salvar?", ou o KWin não rodou
    /// o pedido a tempo. Quem chama confere pela lista de janelas.
    StillOpen,
    /// Nenhuma janela com esse id (já tinha fechado).
    Gone,
}

#[derive(Deserialize)]
struct ReplyEnvelope {
    token: String,
    req_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowsReply {
    #[allow(dead_code)] // validado no envelope antes do parse completo
    token: String,
    #[allow(dead_code)] // validado no envelope antes do parse completo
    req_id: String,
    windows: Vec<RawWindow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWindow {
    id: String,
    app_id: String,
    desktop_file: String,
    title: String,
    minimized: bool,
    active: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivateReply {
    #[allow(dead_code)] // validado no envelope antes do parse completo
    token: String,
    #[allow(dead_code)] // validado no envelope antes do parse completo
    req_id: String,
    ok: bool,
    #[serde(default)]
    deferred: bool,
}

fn valid_window_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= WINDOW_ID_MAX && !id.chars().any(char::is_control)
}

fn parse_reply_envelope(payload: &str) -> io::Result<(String, String)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "resposta KWin inválida");
    if payload.len() > MAX_WINDOWS_REPLY_BYTES {
        return Err(invalid());
    }
    let env: ReplyEnvelope = serde_json::from_str(payload).map_err(|_| invalid())?;
    if env.token.len() > 128 || env.req_id.is_empty() || env.req_id.len() > 64 {
        return Err(invalid());
    }
    Ok((env.token, env.req_id))
}

fn parse_windows_reply(payload: &str) -> io::Result<Vec<OpenWindow>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "lista de janelas KWin inválida");
    if payload.len() > MAX_WINDOWS_REPLY_BYTES {
        return Err(invalid());
    }
    let parsed: WindowsReply = serde_json::from_str(payload).map_err(|_| invalid())?;
    let mut out = Vec::with_capacity(parsed.windows.len().min(MAX_WINDOWS_LIST));
    for w in parsed.windows.into_iter().take(MAX_WINDOWS_LIST) {
        if !valid_window_id(&w.id)
            || w.app_id.len() > 1024
            || w.app_id.chars().any(char::is_control)
            || w.desktop_file.len() > 1024
            || w.desktop_file.chars().any(char::is_control)
        {
            continue;
        }
        out.push(OpenWindow {
            id: w.id,
            app_id: w.app_id,
            desktop_file: w.desktop_file,
            title: w.title,
            minimized: w.minimized,
            active: w.active,
        });
    }
    Ok(out)
}

fn parse_activate_reply(payload: &str) -> io::Result<ActivateReply> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "resposta de ativação inválida");
    if payload.len() > 4096 {
        return Err(invalid());
    }
    serde_json::from_str(payload).map_err(|_| invalid())
}

/// Remove `req_id` do mapa de respostas pendentes e descarrega o script temporário ao sair.
struct OneshotGuard<'a> {
    connection: &'a zbus::Connection,
    plugin: String,
    replies: &'a PendingReplies,
    req_id: String,
    loaded: bool,
}

impl Drop for OneshotGuard<'_> {
    fn drop(&mut self) {
        self.replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.req_id);
        if self.loaded {
            let _ = future::block_on(unload_script(self.connection, &self.plugin));
        }
    }
}

impl KwinHandle {
    /// Pede ao KWin a lista atual de janelas abertas, em ordem de uso (mais recente primeiro).
    /// Só consulta quando chamada; não vigia o KWin com o menu fechado e nunca registra títulos.
    pub fn list_windows(&self) -> io::Result<Vec<OpenWindow>> {
        self.list_windows_with_timeout(WINDOW_OP_TIMEOUT)
    }

    fn list_windows_with_timeout(&self, timeout: Duration) -> io::Result<Vec<OpenWindow>> {
        let reply = self.run_oneshot_script(timeout, |token_js, req_id_js| {
            WINDOW_LIST_SCRIPT
                .replacen("__TOKEN__", token_js, 1)
                .replacen("__REQ_ID__", req_id_js, 1)
        })?;
        let mut windows = parse_windows_reply(&reply.payload)?;
        mru_order_windows(&mut windows, |id| reply.mru.get(id).copied().unwrap_or(0));
        Ok(windows)
    }

    /// Ativa (foca, desminimiza e troca de área virtual se preciso) a janela com `internalId == id`.
    /// Com `bring_to_mouse = true`, leva a janela ao monitor sob o cursor (inclusive se já estava ativa).
    pub fn activate_window(&self, id: &str, bring_to_mouse: bool) -> io::Result<bool> {
        self.activate_window_with_timeout(id, bring_to_mouse, WINDOW_OP_TIMEOUT)
    }

    fn activate_window_with_timeout(
        &self,
        id: &str,
        bring_to_mouse: bool,
        timeout: Duration,
    ) -> io::Result<bool> {
        if !valid_window_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "id de janela inválido",
            ));
        }
        let target_js = serde_json::to_string(id)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "id de janela inválido"))?;
        let bring_js = if bring_to_mouse { "true" } else { "false" };
        // A ativação pode ser publicada antes da resposta do one-shot. A autorização já tem
        // o id exato para que uma troca de área virtual não mova outra janela no caminho.
        let ticket = if bring_to_mouse {
            self.window_moves.lock().ok().map(|mut pending| {
                let ticket = WINDOW_OP_SEQ.fetch_add(1, Ordering::Relaxed);
                let now = Instant::now();
                pending.radial.retain(|_, request| request.until > now);
                pending.radial.insert(
                    id.into(),
                    RadialMove {
                        ticket,
                        until: now + CALL_TIMEOUT * 2 + timeout,
                    },
                );
                ticket
            })
        } else {
            None
        };
        let reply = self
            .run_oneshot_script(timeout, |token_js, req_id_js| {
                WINDOW_ACTIVATE_SCRIPT
                    .replacen("__TOKEN__", token_js, 1)
                    .replacen("__REQ_ID__", req_id_js, 1)
                    .replacen("__TARGET_ID__", &target_js, 1)
                    .replacen("__BRING_TO_MOUSE__", bring_js, 1)
            })
            .and_then(|reply| parse_activate_reply(&reply.payload));
        if let Some(ticket) = ticket
            && let Ok(mut pending) = self.window_moves.lock()
            && let Some(request) = pending.radial.get_mut(id).filter(|r| r.ticket == ticket)
        {
            let now = Instant::now();
            if request.until > now && reply.as_ref().is_ok_and(|r| r.ok && r.deferred) {
                request.until = now + BRING_WINDOW;
            } else {
                pending.radial.remove(id);
            }
        }
        reply.map(|r| r.ok)
    }

    /// Pede ao KWin para fechar a janela com `internalId == id`, como o X da barra de título (a
    /// janela pode perguntar "salvar?"), e espera ela sumir por até [`WINDOW_CLOSE_WAIT`]. Nunca
    /// lê nem registra o título.
    pub fn close_window(&self, id: &str) -> io::Result<WindowClose> {
        self.close_window_with_timeout(id, WINDOW_CLOSE_WAIT)
    }

    fn close_window_with_timeout(&self, id: &str, wait: Duration) -> io::Result<WindowClose> {
        if !valid_window_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "id de janela inválido",
            ));
        }
        let target_js = serde_json::to_string(id)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "id de janela inválido"))?;
        let reply = self.run_oneshot_script(wait, |token_js, req_id_js| {
            WINDOW_CLOSE_SCRIPT
                .replacen("__TOKEN__", token_js, 1)
                .replacen("__REQ_ID__", req_id_js, 1)
                .replacen("__TARGET_ID__", &target_js, 1)
        });
        match reply {
            // Mesmo formato da resposta de ativação: `ok` diz se a janela fechou.
            Ok(reply) => Ok(if parse_activate_reply(&reply.payload)?.ok {
                WindowClose::Closed
            } else {
                WindowClose::Gone
            }),
            // Sem resposta no prazo: a janela não sumiu (perguntou "salvar?") ou o KWin não rodou o
            // script a tempo; não dá para distinguir. Se o KWin estiver fora, a lista pedida em
            // seguida falha e o seletor fecha.
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Ok(WindowClose::StillOpen),
            Err(error) => Err(error),
        }
    }

    fn run_oneshot_script(
        &self,
        timeout: Duration,
        render: impl FnOnce(&str, &str) -> String,
    ) -> io::Result<WindowReply> {
        let seq = WINDOW_OP_SEQ.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("r-{}-{seq}", std::process::id());
        let plugin = format!("toolbox-kwin-op-{}-{seq}", std::process::id());
        let token_js = serde_json::to_string(&self.token)
            .map_err(|_| io::Error::other("token interno inválido"))?;
        let req_id_js = serde_json::to_string(&req_id)
            .map_err(|_| io::Error::other("req_id interno inválido"))?;

        let mut script = script_file()?;
        script.write_all(render(&token_js, &req_id_js).as_bytes())?;
        script.rewind()?;

        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(req_id.clone(), reply_tx);

        let inner = self.connection.inner();
        // Armado antes de `load_script`: se `loadScript` suceder mas `run` falhar, o script
        // ainda será descarregado no Drop (descarregar um nome inexistente é inócuo no KWin).
        let _guard = OneshotGuard {
            connection: inner,
            plugin: plugin.clone(),
            replies: &self.replies,
            req_id,
            loaded: true,
        };

        let path = format!("/proc/{}/fd/{}", std::process::id(), script.as_raw_fd());
        future::block_on(load_script(inner, &path, &plugin)).map_err(bus_error)?;

        reply_rx.recv_timeout(timeout).map_err(|error| match error {
            std::sync::mpsc::RecvTimeoutError::Timeout => {
                io::Error::new(io::ErrorKind::TimedOut, "ponte KWin não respondeu no prazo")
            }
            std::sync::mpsc::RecvTimeoutError::Disconnected => {
                io::Error::new(io::ErrorKind::ConnectionAborted, "ponte KWin encerrada")
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry::WlRegistry;
    use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;

    fn window(token: &str) -> String {
        format!(
            r#"{{"token":"{token}","app_id":"org.kde.konsole","pid":42,"fullscreen":true,"output":"DP-1"}}"#
        )
    }

    #[test]
    fn script_reports_the_window_id_in_every_payload() {
        // Inicial, mudança de saída e ativação não móvel também levam o ID (senão o daemon não
        // distingue duas janelas do mesmo processo e recusa colar por dúvida).
        let start = SCRIPT.find("function publish(").expect("publish");
        let branch = SCRIPT[start..]
            .find("if (activated === true")
            .expect("ramo");
        let base = &SCRIPT[start..start + branch];
        assert_eq!(
            base.matches("window_id").count(),
            2,
            "janela e sem janela: {base}"
        );
        assert!(!SCRIPT[start + branch..].contains("payload.window_id"));
    }

    #[test]
    fn parses_window_and_normalizes_optional_fields() {
        let (token, _, window, _) = parse_window(&window("abc")).expect("mensagem válida");
        assert_eq!(token, "abc");
        assert_eq!(
            window,
            WindowInfo {
                app_id: "org.kde.konsole".into(),
                pid: Some(42),
                window_id: None,
                fullscreen: true,
                output: Some("DP-1".into())
            }
        );
        let (_, _, absent, _) =
            parse_window(r#"{"token":"t","app_id":"","pid":0,"fullscreen":false,"output":""}"#)
                .expect("sem janela");
        assert_eq!(absent, WindowInfo::default());
        assert_eq!(
            parse_window(
                r#"{"token":"t","app_id":"","pid":null,"fullscreen":false,"output":null}"#
            )
            .expect("nulos")
            .2,
            WindowInfo::default()
        );
    }

    #[test]
    fn rejects_invalid_messages_without_reflecting_payload() {
        for payload in [
            "not JSON",
            r#"{"token":"t","app_id":"x"}"#,
            r#"{"app_id":"x","pid":null,"fullscreen":false,"output":null}"#,
            r#"{"token":"t","app_id":"x","pid":-1,"fullscreen":false,"output":null}"#,
            r#"{"token":"t","app_id":"x","pid":4294967296,"fullscreen":false,"output":null}"#,
            r#"{"token":"t","app_id":"x","pid":null,"fullscreen":false,"output":null,"caption":"privado"}"#,
            r#"{"token":"t","app_id":"x\n","pid":null,"fullscreen":false,"output":null}"#,
        ] {
            assert_eq!(
                parse_window(payload)
                    .expect_err("deve rejeitar")
                    .to_string(),
                "mensagem KWin inválida"
            );
        }
        assert!(parse_window(&" ".repeat(8193)).is_err());
        assert!(parse_window(&window(&"a".repeat(129))).is_err());
    }

    #[test]
    fn script_has_no_cursor_polling_or_caption_collection() {
        assert!(!SCRIPT.contains("caption"));
        // O cursor só é lido ao trazer a janela escolhida, nunca em laço.
        assert_eq!(SCRIPT.matches("cursorPos").count(), 1);
        assert!(!SCRIPT.contains("setInterval"));
        assert!(SCRIPT.contains("fullScreenChanged.connect"));
        // Maximizada cobre a saída como tela cheia: o script não pode deduzir
        // tela cheia pela geometria (sonda ao vivo da Task 5 da Fase 2).
        assert!(SCRIPT.contains("fullscreen: w.fullScreen === true"));
        assert!(!SCRIPT.contains("frameGeometry"));
        assert!(!SCRIPT.contains("maximizeMode"));
    }

    #[test]
    fn tokens_are_random_and_rendered_once_into_the_script() {
        let a = random_token().expect("token");
        let b = random_token().expect("token");
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert_eq!(SCRIPT.matches(TOKEN_PLACEHOLDER).count(), 1);
        let script = render_script(&a);
        assert!(!script.contains(TOKEN_PLACEHOLDER));
        assert!(script.contains(&format!("const token = \"{a}\";")));
        assert!(token_matches(&a, &a));
        assert!(!token_matches(&a, &b));
        assert!(!token_matches(&a, &a[..31]));
    }

    #[test]
    fn state_file_is_private_validated_and_only_cleared_when_ours() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join(STATE_FILE);
        assert_eq!(read_state(&path), None);
        fs::write(&path, "x").expect("pré-existente");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("modo");
        write_state(&path, "toolbox-kwin-12-34").expect("gravar");
        assert_eq!(
            fs::metadata(&path).expect("meta").permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(read_state(&path).as_deref(), Some("toolbox-kwin-12-34"));
        clear_state(&path, "toolbox-kwin-99-1");
        assert!(path.exists(), "estado de outra instância não é apagado");
        clear_state(&path, "toolbox-kwin-12-34");
        assert!(!path.exists());
        for bad in [
            "outro-plugin",
            "toolbox-kwin-",
            "toolbox-kwin-1;rm",
            "toolbox-kwin-a",
        ] {
            fs::write(&path, bad).expect("conteúdo");
            assert_eq!(read_state(&path), None, "{bad}");
        }
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).expect("symlink");
        assert!(write_state(&link, "toolbox-kwin-1-1").is_err());
    }

    #[test]
    fn disarmed_guardian_exits_without_running_busctl() {
        let started = Instant::now();
        let mut guardian = Guardian::spawn("toolbox-kwin-0-0").expect("guardião");
        let pid = guardian.pid;
        guardian.disarm();
        drop(guardian);
        assert!(started.elapsed() < Duration::from_secs(2));
        // Recolhido: o pid não existe mais como filho.
        // SAFETY: consulta não bloqueante; ECHILD esperado.
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
    }

    #[test]
    fn reap_with_deadline_kills_a_stuck_child() {
        let mut child = std::process::Command::new("/usr/bin/sleep")
            .arg("10")
            .spawn()
            .expect("sleep");
        let started = Instant::now();
        reap_with_deadline(child.id() as libc::pid_t, Duration::from_millis(50));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!Path::new(&format!("/proc/{}", child.id())).exists());
        // Já recolhido por reap_with_deadline: o wait do std só confirma (ECHILD).
        assert!(child.wait().is_err());
    }

    // --- KWin falso num barramento D-Bus privado (dbus-daemon do sistema). ---

    #[derive(Clone, Default)]
    struct Calls(Arc<Mutex<Vec<String>>>);
    impl Calls {
        fn push(&self, call: String) {
            self.0.lock().expect("chamadas").push(call);
        }
        fn list(&self) -> Vec<String> {
            self.0.lock().expect("chamadas").clone()
        }
    }

    struct FakeScripting {
        calls: Calls,
        scripts: Arc<Mutex<Vec<String>>>,
    }

    #[zbus::interface(name = "org.kde.kwin.Scripting")]
    impl FakeScripting {
        #[zbus(name = "loadScript")]
        fn load_script(&self, path: String, plugin: String) -> i32 {
            // O memfd do daemon é lido pelo caminho em /proc, como no KWin real.
            if let Ok(text) = fs::read_to_string(&path) {
                self.scripts.lock().expect("scripts").push(text);
            }
            self.calls.push(format!("load {plugin}"));
            7
        }
        #[zbus(name = "unloadScript")]
        fn unload_script(&self, plugin: String) -> bool {
            self.calls.push(format!("unload {plugin}"));
            true
        }
    }

    struct FakeScript(Calls);

    #[zbus::interface(name = "org.kde.kwin.Script")]
    impl FakeScript {
        #[zbus(name = "run")]
        fn run(&self) {
            self.0.push("run".into());
        }
    }

    struct RejectScripting;

    #[zbus::interface(name = "org.kde.kwin.Scripting")]
    impl RejectScripting {
        #[zbus(name = "loadScript")]
        fn load_script(&self, _path: &str, _plugin: &str) -> i32 {
            -1
        }
    }

    struct PrivateBus {
        _dir: tempfile::TempDir,
        daemon: std::process::Child,
        address: String,
    }

    impl PrivateBus {
        fn start() -> Self {
            let dir = tempfile::tempdir().expect("dir");
            let socket = dir.path().join("bus");
            let config = dir.path().join("bus.conf");
            fs::write(
                &config,
                format!(
                    "<busconfig><type>session</type><listen>unix:path={}</listen>\
                     <auth>EXTERNAL</auth><policy context=\"default\">\
                     <allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/>\
                     <allow own=\"*\"/></policy></busconfig>",
                    socket.display()
                ),
            )
            .expect("config");
            let mut daemon = std::process::Command::new("/usr/bin/dbus-daemon")
                .arg(format!("--config-file={}", config.display()))
                .args(["--nofork", "--print-address=1"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("dbus-daemon");
            let mut line = String::new();
            io::BufRead::read_line(
                &mut io::BufReader::new(daemon.stdout.take().expect("stdout")),
                &mut line,
            )
            .expect("endereço");
            Self {
                _dir: dir,
                daemon,
                address: line.trim().to_owned(),
            }
        }

        fn connect(&self) -> Connection {
            Builder::address(self.address.as_str())
                .expect("endereço")
                .method_timeout(CALL_TIMEOUT)
                .build()
                .expect("conexão privada")
        }

        fn fake_kwin(&self, calls: &Calls, scripts: &Arc<Mutex<Vec<String>>>) -> Connection {
            // Pelo `Builder`, o nome só é pedido com o ObjectServer já recebendo. Com
            // `object_server()` + `request_name`, uma chamada feita logo após o
            // `NameOwnerChanged` podia chegar antes da task dele e ficar sem resposta.
            Builder::address(self.address.as_str())
                .expect("endereço")
                .method_timeout(CALL_TIMEOUT)
                .serve_at(
                    "/Scripting",
                    FakeScripting {
                        calls: calls.clone(),
                        scripts: Arc::clone(scripts),
                    },
                )
                .expect("Scripting")
                .serve_at("/Scripting/Script7", FakeScript(calls.clone()))
                .expect("Script")
                .name(KWIN)
                .expect("nome do KWin")
                .build()
                .expect("KWin falso")
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    fn report(from: &Connection, payload: &str) -> zbus::Result<bool> {
        from.call_method(Some(SERVICE), OBJECT, Some(SERVICE), "Report", &(payload,))?
            .body()
            .deserialize()
    }

    fn assert_no_active_window(rx: &Receiver<DaemonEvent>) {
        let event = rx.recv_timeout(CALL_TIMEOUT).expect("janela limpa");
        assert!(
            matches!(&event, DaemonEvent::ActiveWindow(w) if *w == WindowInfo::default()),
            "esperava invalidar a janela ativa, veio {event:?}",
        );
    }

    fn integration_message(rx: &Receiver<DaemonEvent>) -> String {
        loop {
            match rx.recv_timeout(CALL_TIMEOUT).expect("evento") {
                DaemonEvent::IntegrationError { message, .. } => return message,
                _ => continue,
            }
        }
    }

    fn token_of(script: &str) -> String {
        let start = script.find("const token = \"").expect("linha do token") + 15;
        script[start..start + 32].to_owned()
    }

    fn req_id_of(script: &str) -> String {
        let start = script.find("const reqId = \"").expect("linha do reqId") + 15;
        let rest = &script[start..];
        let end = rest.find('"').expect("fim do reqId");
        rest[..end].to_owned()
    }

    #[test]
    fn fake_kwin_answers_as_soon_as_it_owns_the_name() {
        let bus = PrivateBus::start();
        let client = bus.connect();
        let mut owners = zbus::blocking::fdo::DBusProxy::new(&client)
            .expect("barramento")
            .receive_name_owner_changed_with_args(&[(0, KWIN)])
            .expect("sinais");
        // Repetido porque a janela é curta: é o que o observador faz num reinício do KWin.
        for round in 0..200 {
            std::thread::scope(|scope| {
                // Em outra thread, para o cliente reagir ao sinal na mesma hora.
                let server = scope.spawn(|| bus.fake_kwin(&Calls::default(), &Default::default()));
                owners
                    .find(|signal| signal.args().is_ok_and(|a| a.new_owner().is_some()))
                    .expect("novo dono");
                client
                    .call_method(
                        Some(KWIN),
                        "/Scripting",
                        Some("org.kde.kwin.Scripting"),
                        "unloadScript",
                        &("x",),
                    )
                    .unwrap_or_else(|error| panic!("volta {round}: sem resposta: {error}"));
                drop(server.join().expect("KWin falso"));
            });
        }
    }

    #[test]
    fn fake_kwin_token_state_restart_and_clean_shutdown() {
        let bus = PrivateBus::start();
        let calls = Calls::default();
        let scripts = Arc::new(Mutex::new(Vec::new()));
        let kwin = bus.fake_kwin(&calls, &scripts);
        let state_dir = tempfile::tempdir().expect("runtime falso");
        let state = state_dir.path().join(STATE_FILE);
        write_state(&state, "toolbox-kwin-1-2").expect("sobra anterior");

        let (tx, rx) = channel();
        let handle = KwinHandle::start(bus.connect(), tx, Some(state.clone())).expect("ponte");
        let plugin = handle.plugin.clone();
        assert_eq!(
            calls.list(),
            [
                "unload toolbox-kwin-1-2".to_string(),
                format!("load {plugin}"),
                "run".into()
            ]
        );
        assert_eq!(read_state(&state).as_deref(), Some(plugin.as_str()));
        assert_eq!(
            fs::metadata(&state).expect("estado").permissions().mode() & 0o777,
            0o600
        );

        // Token: só o do script carregado, e só vindo do KWin.
        let token = token_of(&scripts.lock().expect("scripts")[0]);
        report(&kwin, &window(&token)).expect("mensagem do KWin com token");
        assert!(matches!(
            rx.recv_timeout(CALL_TIMEOUT).expect("janela"),
            DaemonEvent::ActiveWindow(_)
        ));
        assert!(report(&kwin, &window(&"0".repeat(32))).is_err());
        let intruder = bus.connect();
        assert!(report(&intruder, &window(&token)).is_err());
        assert!(
            rx.try_recv().is_err(),
            "mensagens recusadas não viram eventos"
        );

        // A perda do dono precisa invalidar o relatório anterior antes do erro.
        kwin.release_name(KWIN).expect("KWin sai");
        assert_no_active_window(&rx);
        assert!(integration_message(&rx).contains("aguarda"));
        drop(kwin);

        // Um dono que recusa o script não pode manter uma janela em cache.
        let broken = Builder::address(bus.address.as_str())
            .expect("endereço")
            .method_timeout(CALL_TIMEOUT)
            .serve_at("/Scripting", RejectScripting)
            .expect("Scripting")
            .name(KWIN)
            .expect("nome")
            .build()
            .expect("KWin que recusa script");
        assert_no_active_window(&rx);
        assert!(integration_message(&rx).contains("falha ao recarregar"));
        assert!(report(&broken, &window(&token)).is_err());
        broken
            .release_name(KWIN)
            .expect("KWin que recusa script sai");
        assert_no_active_window(&rx);
        assert!(integration_message(&rx).contains("aguarda"));
        drop(broken);

        let restarted_calls = Calls::default();
        let restarted = bus.fake_kwin(&restarted_calls, &scripts);
        assert!(integration_message(&rx).contains("recarregado"));
        assert_eq!(
            restarted_calls.list(),
            [format!("load {plugin}"), "run".into()]
        );
        let reloaded_token = token_of(&scripts.lock().expect("scripts")[1]);
        assert_eq!(reloaded_token, token);
        report(&restarted, &window(&token)).expect("novo KWin aceito");
        assert!(matches!(
            rx.recv_timeout(CALL_TIMEOUT).expect("janela"),
            DaemonEvent::ActiveWindow(_)
        ));

        // Desligamento limpo: descarrega, apaga o estado e o guardião não roda busctl.
        let started = Instant::now();
        drop(handle);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            restarted_calls.list().last().map(String::as_str),
            Some(format!("unload {plugin}").as_str())
        );
        assert!(!state.exists());
    }

    #[test]
    fn window_switch_accepts_one_activation_during_the_hold_or_on_release() {
        let bus = PrivateBus::start();
        let scripts = Arc::new(Mutex::new(Vec::new()));
        let kwin = bus.fake_kwin(&Calls::default(), &scripts);
        let (tx, _rx) = channel();
        let handle = KwinHandle::start(bus.connect(), tx, None).expect("ponte");
        let token = token_of(&scripts.lock().expect("scripts")[0]);
        let other = window(&token);
        let activated = other.replacen('{', "{\"activated\":true,", 1);
        let ask = |payload: &str| report(&kwin, payload).expect("resposta");

        assert!(!ask(&activated), "Alt+Tab do teclado não muda");
        handle.begin_window_switch();
        assert!(!ask(&other), "mudança de tela cheia não consome o pedido");
        assert!(ask(&activated), "o clique confirma com o Alt segurado");
        handle.refresh_window_switch();
        handle.finish_window_switch();
        assert!(!ask(&activated), "a soltura não rearma após o clique");

        handle.begin_window_switch();
        handle.finish_window_switch();
        assert!(ask(&activated), "soltar o Alt também pode confirmar");

        handle.begin_window_switch();
        handle.cancel_window_switch();
        handle.finish_window_switch();
        assert!(
            !ask(&activated),
            "atalho interrompido não move outra janela"
        );

        handle.begin_window_switch();
        handle.finish_window_switch();
        // A ativação do seletor vem logo após soltar; mais tarde já é outra coisa.
        std::thread::sleep(Duration::from_millis(450));
        assert!(!ask(&activated), "pedido vencido");
    }

    /// Roda o script num `workspace` falso (node) e devolve os destinos dos movimentos.
    /// `reverts`: o cliente desfaz o movimento essas vezes (confirmação atrasada).
    fn moves(window_output: &str, reply: bool, normal: bool, reverts: u32) -> Option<String> {
        let harness = format!(
            r#"
const left = {{name: "A"}}, right = {{name: "B"}};
const outputs = {{A: left, B: right}};
const signal = () => {{ let f = []; return {{connect: (g) => f.push(g), disconnect: (g) => {{ f = f.filter((h) => h !== g); }}, emit: (x) => f.slice().forEach((g) => g(x))}}; }};
const moved = [];
const w = {{resourceClass: "app", pid: 1, fullScreen: false, output: outputs["{window_output}"],
    normalWindow: {normal}, dialog: false, moveableAcrossScreens: true, fullScreenChanged: signal(), outputChanged: signal()}};
const workspace = {{activeWindow: null, cursorPos: {{x: 0, y: 0}}, windowList: () => [],
    windowAdded: signal(), windowRemoved: signal(), windowActivated: signal(),
    screenAt: () => left, 
    sendClientToScreen: (c, o) => {{ moved.push(o.name); c.output = o; c.outputChanged.emit(); }}}};
function callDBus(...args) {{
    const last = args[args.length - 1];
    if (typeof last === "function") last({reply});
}}
{script}
workspace.activeWindow = w;
workspace.windowActivated.emit(w);
for (let i = 0; i < {reverts}; i++) {{ w.output = right; w.outputChanged.emit(); }}
process.stdout.write(moved.join(","));
"#,
            script = render_script("t"),
        );
        let out = std::process::Command::new("node")
            .args(["-e", &harness])
            .output()
            .ok()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    #[test]
    fn script_moves_only_a_requested_window_from_another_monitor() {
        let Some(other_monitor) = moves("B", true, true, 0) else {
            eprintln!("node ausente: regra do script não testada");
            return;
        };
        assert_eq!(other_monitor, "A", "vai para o monitor do mouse");
        assert_eq!(
            moves("A", true, true, 0).as_deref(),
            Some(""),
            "mesmo monitor"
        );
        assert_eq!(
            moves("B", false, true, 0).as_deref(),
            Some(""),
            "sem pedido"
        );
        assert_eq!(
            moves("B", true, false, 0).as_deref(),
            Some(""),
            "painel, área de trabalho"
        );
        assert_eq!(
            moves("B", true, true, 1).as_deref(),
            Some("A,A"),
            "maximizada: o cliente desfaz o movimento e ele é refeito"
        );
        assert_eq!(
            moves("B", true, true, 20).as_deref(),
            Some("A,A,A,A"),
            "sem disputa sem fim"
        );
    }

    /// Recebe as respostas dos scripts de sonda do teste isolado.
    struct Probe(Sender<String>);

    #[zbus::interface(name = "dev.toolbox.Probe")]
    impl Probe {
        fn note(&self, text: String) {
            let _ = self.0.send(text);
        }
    }

    /// Roda `body` uma vez no KWin; o script responde com `note(texto)`.
    fn probe(connection: &Connection, rx: &Receiver<String>, n: u32, body: &str) -> String {
        let mut file = tempfile::NamedTempFile::new().expect("sonda");
        write!(
            file,
            "function note(t) {{ callDBus('dev.toolbox.Probe', '/probe', 'dev.toolbox.Probe', \
             'Note', String(t)); }}\n{body}"
        )
        .expect("sonda");
        let plugin = format!("toolbox-probe-{n}");
        let path = file.path().to_str().expect("caminho");
        future::block_on(load_script(connection.inner(), path, &plugin)).expect("sonda carregada");
        let answer = rx.recv_timeout(CALL_TIMEOUT).expect("resposta da sonda");
        future::block_on(unload_script(connection.inner(), &plugin)).expect("sonda removida");
        answer
    }

    /// Mesmo ambiente descartável de `live_bring_window_isolated`, sem injeção de entrada.
    #[test]
    #[ignore = "requer um KWin virtual isolado com dois monitores"]
    fn live_radial_bring_maximized_window_isolated() {
        assert!(std::env::var_os("TOOLBOX_ISOLATED_KWIN").is_some());
        let (tx, events) = channel();
        let handle = KwinHandle::spawn(tx).expect("ponte");
        let (probe_tx, rx) = channel();
        let connection = Builder::session()
            .and_then(|b| b.serve_at("/probe", Probe(probe_tx)))
            .and_then(|b| b.name("dev.toolbox.Probe"))
            .and_then(Builder::build)
            .expect("sonda no barramento");
        let open = || {
            let child = std::process::Command::new("kdialog")
                .args(["--textbox", "/dev/null"])
                .env("QT_QPA_PLATFORM", "wayland")
                .spawn()
                .expect("janela de teste");
            std::thread::sleep(Duration::from_secs(1));
            child
        };
        let mut a = open();
        let mut b = open();
        let find = format!(
            "const a = workspace.windowList().find(w => w.pid === {});\n\
             const b = workspace.windowList().find(w => w.pid === {});\n\
             const here = workspace.screenAt(workspace.cursorPos);\n\
             const there = workspace.screens.find(s => s !== here);\n",
            a.id(),
            b.id()
        );
        let mut n = 0;
        let mut run = |body: &str| {
            n += 1;
            probe(&connection, &rx, n, &format!("{find}{body}"))
        };
        let id = run(
            "workspace.sendClientToScreen(a, there); a.setMaximize(true, true); \
                      workspace.activeWindow = b; note(a.internalId);",
        );
        let state = "note([a.output === here ? 'mouse' : 'outro', a.maximizeMode, \
                     workspace.activeWindow === a ? 'A' : 'B'].join(' '));";
        let settle = || std::thread::sleep(Duration::from_millis(500));
        settle();
        assert_eq!(run(state), "outro 3 B", "posição inicial");
        events.try_iter().for_each(drop);
        assert!(handle.activate_window(&id, true).expect("seleção radial"));
        std::thread::sleep(Duration::from_millis(250));
        // Simula a confirmação tardia da geometria antiga no KWin. Clientes rápidos podem
        // confirmar sem regressão, então provocamos o retorno uma vez para testar a retentativa.
        let fallback = run("if (a.output === here) { \
                            workspace.sendClientToScreen(a, there); note('retorno provocado'); \
                            } else { note('já voltou'); }");
        settle();
        let chosen = run(state);
        let outputs: Vec<_> = events
            .try_iter()
            .filter_map(|event| match event {
                DaemonEvent::ActiveWindow(w) if w.pid == Some(a.id()) => w.output,
                _ => None,
            })
            .collect();
        println!("radial, janela inativa: {chosen}, {fallback}, saídas={outputs:?}");
        assert_eq!(
            chosen, "mouse 3 A",
            "janela recém-ativada permanece maximizada no destino"
        );

        std::thread::sleep(Duration::from_secs(1));
        run("workspace.sendClientToScreen(a, there); note('reposicionada');");
        settle();
        assert_eq!(run(state), "outro 3 A", "janela já ativa do outro lado");
        assert!(handle.activate_window(&id, false).expect("sem mover"));
        settle();
        assert_eq!(run(state), "outro 3 A", "opção desligada conserva a saída");
        assert!(
            handle
                .activate_window(&id, true)
                .expect("mover janela ativa")
        );
        settle();
        let chosen = run(state);
        println!("radial, janela já ativa: {chosen}");
        assert_eq!(
            chosen, "mouse 3 A",
            "janela já ativa também muda de monitor"
        );
        let _ = (a.kill(), b.kill(), a.wait(), b.wait());
    }

    struct TabboxInput;
    wayland_client::delegate_noop!(TabboxInput: ignore OrgKdeKwinFakeInput);
    impl wayland_client::Dispatch<WlRegistry, GlobalListContents> for TabboxInput {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wayland_client::protocol::wl_registry::Event,
            _: &GlobalListContents,
            _: &wayland_client::Connection,
            _: &wayland_client::QueueHandle<Self>,
        ) {
        }
    }

    /// Só num KWin virtual descartável com dois monitores (nunca na sessão real):
    ///
    /// ```text
    /// D=$(mktemp -d); mkdir -m700 "$D/run" "$D/config"
    /// printf '[TabBox]\nLayoutName=org.kde.breeze.desktop\n' > "$D/config/kwinrc"
    /// env -u WAYLAND_DISPLAY -u DISPLAY HOME="$D" XDG_CONFIG_HOME="$D/config" \
    ///   XDG_DATA_HOME="$D/data" XDG_CACHE_HOME="$D/cache" XDG_RUNTIME_DIR="$D/run" \
    ///   CARGO_HOME="$HOME/.cargo" RUSTUP_HOME="$HOME/.rustup" \
    ///   TOOLBOX_ISOLATED_KWIN=1 timeout 120 dbus-run-session -- sh -c '
    ///   kwin_wayland --virtual --output-count 2 --socket tbx --no-lockscreen & sleep 3
    ///   WAYLAND_DISPLAY=tbx cargo test -p toolbox-linux live_bring_window_isolated \
    ///     -- --ignored --nocapture; kill $!'
    /// ```
    #[test]
    #[ignore = "requer um KWin virtual isolado com dois monitores"]
    fn live_bring_window_isolated() {
        assert!(
            std::env::var_os("TOOLBOX_ISOLATED_KWIN").is_some(),
            "recusado fora do KWin isolado: este teste move janelas"
        );
        let (tx, _events) = channel();
        let handle = KwinHandle::spawn(tx).expect("ponte");
        let (probe_tx, rx) = channel();
        let connection = Builder::session()
            .and_then(|b| b.serve_at("/probe", Probe(probe_tx)))
            .and_then(|b| b.name("dev.toolbox.Probe"))
            .and_then(Builder::build)
            .expect("sonda no barramento");
        let wayland = wayland_client::Connection::connect_to_env().expect("Wayland virtual");
        let (globals, mut queue) = registry_queue_init::<TabboxInput>(&wayland).expect("globais");
        let input: OrgKdeKwinFakeInput = globals
            .bind(&queue.handle(), 4..=4, ())
            .expect("fake input");
        input.authenticate("ToolBox".into(), "Autoteste no KWin virtual".into());
        let mut sync = || {
            queue.roundtrip(&mut TabboxInput).expect("evento entregue");
        };
        let tap = || {
            input.keyboard_key(15, 1); // Tab
            input.keyboard_key(15, 0);
        };
        let hold = || {
            input.keyboard_key(56, 1); // Alt esquerdo
            tap();
        };
        let release = || input.keyboard_key(56, 0);
        input.pointer_motion_absolute(512.0, 384.0);
        sync();
        let open = || {
            std::process::Command::new("kdialog")
                .args(["--textbox", "/dev/null", "--title", "teste-toolbox"])
                .env("QT_QPA_PLATFORM", "wayland")
                .spawn()
                .expect("kdialog")
        };
        let mut a = open();
        std::thread::sleep(Duration::from_secs(2));
        let mut b = open();
        std::thread::sleep(Duration::from_secs(2));
        let find = format!(
            "const a = workspace.windowList().find(w => w.pid === {});\n\
             const b = workspace.windowList().find(w => w.pid === {});\n\
             const here = workspace.screenAt(workspace.cursorPos);\n\
             const there = workspace.screens.find(s => s !== here);\n",
            a.id(),
            b.id()
        );
        let mut n = 0;
        let mut run = |body: &str| {
            n += 1;
            probe(&connection, &rx, n, &format!("{find}{body}"))
        };
        let settle = || std::thread::sleep(Duration::from_millis(500));
        let state = "note([a.output === here ? 'mouse' : 'outro', a.maximizeMode, \
                     workspace.activeWindow === a ? 'A' : 'B'].join(' '));";
        let away = "workspace.sendClientToScreen(b, here); workspace.sendClientToScreen(a, there); \
                    a.setMaximize(true, true); workspace.activeWindow = b; note(workspace.screens.length);";

        assert_eq!(run(away), "2");
        settle();
        assert_eq!(run(state), "outro 3 B", "posição inicial");
        hold();
        sync();
        settle();
        release();
        sync();
        settle();
        assert_eq!(run(state), "outro 3 A", "Alt+Tab sem pedido");

        run(away);
        settle();
        handle.begin_window_switch();
        hold();
        sync();
        settle();
        // O layout Breeze mostra as duas miniaturas lado a lado, com B à esquerda.
        let coords = run(
            "const picker = workspace.windowList().find(w => w !== a && w !== b); \
                          const rect = picker.frameGeometry; \
                          note([rect.x + 3 * rect.width / 4, rect.y + rect.height / 3].join(' '));",
        );
        let (x, y) = coords.split_once(' ').expect("geometria do seletor");
        input.pointer_motion_absolute(x.parse().expect("x"), y.parse().expect("y"));
        input.button(u32::from(crate::sys::BTN_LEFT), 1);
        input.button(u32::from(crate::sys::BTN_LEFT), 0);
        sync();
        settle();
        let clicked = run(state);
        println!("clique com Alt segurado: {clicked}");
        assert!(
            clicked.ends_with(" 3 A"),
            "o próprio seletor deve confirmar A"
        );
        handle.finish_window_switch();
        release();
        sync();
        settle();
        let chosen = run(state);
        println!("depois de soltar Alt: {chosen}");
        assert_eq!(chosen, "mouse 3 A", "a janela escolhida vem maximizada");

        // Deixa expirar a repetição de movimento da confirmação anterior.
        std::thread::sleep(Duration::from_secs(1));
        run(away);
        settle();
        assert_eq!(run(state), "outro 3 B", "posição inicial");
        handle.begin_window_switch();
        hold();
        sync();
        settle();
        // Dois entalhes da roda enviam mais dois Tab e voltam à seleção de A.
        for _ in 0..2 {
            handle.refresh_window_switch();
            tap();
            sync();
        }
        assert_eq!(run(state), "outro 3 B", "navegar não muda o foco");
        handle.finish_window_switch();
        release();
        sync();
        settle();
        let chosen = run(state);
        println!("confirmação só ao soltar Alt: {chosen}");
        assert_eq!(chosen, "mouse 3 A", "a soltura também traz a janela");

        let _ = (a.kill(), b.kill(), a.wait(), b.wait());
    }

    /// Executar manualmente: timeout 15 cargo test -p toolbox-linux
    /// kwin::tests::live_spawn_and_drop -- --ignored --exact --nocapture
    #[test]
    #[ignore = "requer sessão KWin real; não faz parte dos testes automáticos"]
    fn live_spawn_and_drop() {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = KwinHandle::spawn(tx).expect("KWin real");
        let plugin = handle.plugin.clone();
        assert!(matches!(
            rx.recv_timeout(CALL_TIMEOUT).expect("evento inicial"),
            DaemonEvent::ActiveWindow(_)
        ));
        let (second_tx, _) = std::sync::mpsc::channel();
        assert_eq!(
            KwinHandle::spawn(second_tx)
                .expect_err("instância exclusiva")
                .kind(),
            io::ErrorKind::AddrInUse
        );
        drop(handle);
        assert!(!live_loaded(&plugin));
        assert_ne!(
            state_path().and_then(|path| read_state(&path)).as_deref(),
            Some(plugin.as_str())
        );
        println!("KWin: evento inicial, exclusão mútua, Drop e estado verificados");
    }

    fn live_loaded(plugin: &str) -> bool {
        let connection = Builder::session()
            .expect("builder")
            .method_timeout(CALL_TIMEOUT)
            .build()
            .expect("sessão");
        connection
            .call_method(
                Some(KWIN),
                "/Scripting",
                Some("org.kde.kwin.Scripting"),
                "isScriptLoaded",
                &(plugin,),
            )
            .expect("consulta")
            .body()
            .deserialize()
            .expect("bool")
    }

    /// Observa a janela ativa pela ponte real, só lendo (não mexe em janelas).
    /// Imprime app_id, tela cheia e saída; nunca títulos.
    /// timeout 20 cargo test -p toolbox-linux kwin::tests::live_observe_active_window
    /// -- --ignored --exact --nocapture   (TOOLBOX_KWIN_OBSERVE_SECS, padrão 5, máx. 15)
    #[test]
    #[ignore = "requer sessão KWin real; só observa"]
    fn live_observe_active_window() {
        let secs = std::env::var("TOOLBOX_KWIN_OBSERVE_SECS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(5)
            .min(15);
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = KwinHandle::spawn(tx).expect("KWin real");
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut seen = 0;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(DaemonEvent::ActiveWindow(w)) => {
                    seen += 1;
                    println!(
                        "KWIN_ACTIVE app_id={} fullscreen={} output={}",
                        w.app_id,
                        w.fullscreen,
                        w.output.as_deref().unwrap_or("-")
                    );
                }
                Ok(other) => println!("KWIN_EVENT {other:?}"),
                Err(_) => break,
            }
        }
        drop(handle);
        assert!(seen >= 1, "a ponte não publicou a janela ativa");
    }

    /// Exercício limitado pelo timeout do processo pai; não captura entrada.
    #[test]
    #[ignore = "trabalhador privado do autoteste SIGKILL"]
    fn live_kill_worker() {
        if std::env::var_os("TOOLBOX_KWIN_KILL_WORKER").is_none() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = KwinHandle::spawn(tx).expect("KWin real");
        assert!(matches!(
            rx.recv_timeout(CALL_TIMEOUT).expect("evento inicial"),
            DaemonEvent::ActiveWindow(_)
        ));
        println!("TOOLBOX_KWIN_READY {}", handle.plugin);
        std::io::stdout().flush().expect("flush");
        loop {
            std::thread::park();
        }
    }

    /// timeout 20 cargo test -p toolbox-linux kwin::tests::live_sigkill_cleanup
    /// -- --ignored --exact --nocapture
    #[test]
    #[ignore = "requer KWin real; mata somente o trabalhador criado pelo teste"]
    fn live_sigkill_cleanup() {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        let mut child = Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--ignored",
                "--exact",
                "kwin::tests::live_kill_worker",
                "--nocapture",
            ])
            .env("TOOLBOX_KWIN_KILL_WORKER", "1")
            .stdout(Stdio::piped())
            .spawn()
            .expect("worker");
        let mut output = std::io::BufReader::new(child.stdout.take().expect("stdout"));
        let plugin = loop {
            let mut line = String::new();
            assert!(
                output.read_line(&mut line).expect("linha") > 0,
                "worker terminou antes de iniciar"
            );
            if let Some(plugin) = line.trim().strip_prefix("TOOLBOX_KWIN_READY ") {
                break plugin.to_owned();
            }
        };
        child.kill().expect("SIGKILL");
        child.wait().expect("recolher worker");
        let deadline = Instant::now() + CALL_TIMEOUT;
        while live_loaded(&plugin) {
            assert!(Instant::now() < deadline, "guardião não removeu script");
            std::thread::sleep(Duration::from_millis(10));
        }
        // O estado da instância morta fica; a próxima partida o usa e o substitui.
        let (tx, _rx) = std::sync::mpsc::channel();
        let next = KwinHandle::spawn(tx).expect("nova instância");
        assert_eq!(
            state_path().and_then(|path| read_state(&path)).as_deref(),
            Some(next.plugin.as_str())
        );
        drop(next);
        println!("KWin: SIGKILL do trabalhador descarregou o script via guardião");
    }

    // ---- Leva 3b, Task 12: testes com KWin falso para listar e ativar janelas ----

    fn reply_from(from: &Connection, payload: &str) -> zbus::Result<()> {
        from.call_method(Some(SERVICE), OBJECT, Some(SERVICE), "Reply", &(payload,))
            .map(drop)
    }

    #[test]
    fn fake_kwin_lists_windows_activates_and_rejects_untrusted_replies() {
        let bus = PrivateBus::start();
        let calls = Calls::default();
        let scripts = Arc::new(Mutex::new(Vec::new()));
        let kwin = bus.fake_kwin(&calls, &scripts);
        let state_dir = tempfile::tempdir().expect("runtime falso");
        let state = state_dir.path().join(STATE_FILE);

        let (tx, _rx) = channel();
        let handle = KwinHandle::start(bus.connect(), tx, Some(state)).expect("ponte");
        let token = token_of(&scripts.lock().expect("scripts")[0]);

        // Rejeita resposta de intruso e com token inválido.
        let intruder = bus.connect();
        assert!(
            reply_from(
                &intruder,
                &format!(r#"{{"token":"{token}","req_id":"r1","windows":[]}}"#)
            )
            .is_err()
        );
        assert!(
            reply_from(
                &kwin,
                r#"{"token":"00000000000000000000000000000000","req_id":"r1","windows":[]}"#
            )
            .is_err()
        );

        let mru_update = |from: &Connection, token: &str, id: &str, rank: &str| {
            from.call_method(
                Some(SERVICE),
                OBJECT,
                Some(SERVICE),
                "MruUpdate",
                &(token, id, rank),
            )
        };
        assert!(mru_update(&intruder, &token, "{w3}", "3").is_err());
        assert!(mru_update(&kwin, "inválido", "{w3}", "3").is_err());
        mru_update(&kwin, &token, "{w3}", "1").expect("primeira ativação");
        mru_update(&kwin, &token, "{w2}", "2").expect("segunda ativação");
        mru_update(&kwin, &token, "{w1}", "3").expect("terceira ativação");
        mru_update(&kwin, &token, "{w1}", "0").expect("janela removida");

        // Simula o KWin executando o script one-shot de listagem e respondendo via Reply.
        let scripts_for_list = Arc::clone(&scripts);
        let kwin_for_list = kwin.clone();
        let responder = std::thread::spawn(move || {
            let deadline = Instant::now() + CALL_TIMEOUT;
            let script = loop {
                let list = scripts_for_list.lock().expect("scripts");
                if list.len() >= 2 {
                    break list[1].clone();
                }
                drop(list);
                assert!(
                    Instant::now() < deadline,
                    "script de listagem não foi carregado"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            let req_id = req_id_of(&script);
            let tok = token_of(&script);
            let payload = format!(
                r#"{{"token":"{tok}","req_id":"{req_id}","windows":[{{"id":"{{w1}}","app_id":"firefox","desktop_file":"firefox","title":"Docs Rust","minimized":false,"active":false}},{{"id":"{{w3}}","app_id":"dolphin","desktop_file":"dolphin","title":"","minimized":false,"active":true}},{{"id":"{{w2}}","app_id":"org.kde.konsole","desktop_file":"org.kde.konsole","title":"bash","minimized":true,"active":false}}]}}"#
            );
            reply_from(&kwin_for_list, &payload).expect("reply lista");
        });

        let windows = handle.list_windows().expect("lista de janelas");
        responder.join().expect("responder lista");
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].id, "{w3}");
        assert!(windows[0].active);
        assert_eq!(windows[1].id, "{w2}");
        assert!(windows[1].minimized);
        assert_eq!(windows[2].id, "{w1}");
        assert_eq!(windows[2].desktop_file, "firefox");
        assert_eq!(windows[2].title, "Docs Rust");

        // Simula o KWin executando o script one-shot de ativação por id (sem e com bring_to_mouse).
        let scripts_for_act = Arc::clone(&scripts);
        let kwin_for_act = kwin.clone();
        let activator = std::thread::spawn(move || {
            let deadline = Instant::now() + CALL_TIMEOUT;
            let script = loop {
                let list = scripts_for_act.lock().expect("scripts");
                if list.len() >= 3 {
                    break list[2].clone();
                }
                drop(list);
                assert!(
                    Instant::now() < deadline,
                    "script de ativação não foi carregado"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            assert!(script.contains("\"{w2}\""), "id alvo no script");
            assert!(
                script.contains("const bringToMouse = false;"),
                "bringToMouse desligado"
            );
            let req_id = req_id_of(&script);
            let tok = token_of(&script);
            let payload = format!(r#"{{"token":"{tok}","req_id":"{req_id}","ok":true}}"#);
            reply_from(&kwin_for_act, &payload).expect("reply ativação");
        });

        let activated = handle.activate_window("{w2}", false).expect("ativação");
        activator.join().expect("activator");
        assert!(activated);

        // Uma nova ativação deve usar o pedido do script persistente só para a janela escolhida.
        let scripts_for_bring = Arc::clone(&scripts);
        let kwin_for_bring = kwin.clone();
        let bringer = std::thread::spawn(move || {
            let deadline = Instant::now() + CALL_TIMEOUT;
            let script = loop {
                let list = scripts_for_bring.lock().expect("scripts");
                if list.len() >= 4 {
                    break list[3].clone();
                }
                drop(list);
                assert!(
                    Instant::now() < deadline,
                    "script de ativação (bring) não foi carregado"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            assert!(script.contains("\"{w1}\""), "id alvo no script");
            assert!(
                script.contains("const bringToMouse = true;"),
                "bringToMouse ligado"
            );
            assert!(script.contains("workspace.screenAt(workspace.cursorPos)"));
            assert!(script.contains("workspace.sendClientToScreen(w, target)"));
            let req_id = req_id_of(&script);
            let tok = token_of(&script);
            let ask = |id: &str| {
                let payload = window(&tok).replacen(
                    '{',
                    &format!(r#"{{"activated":true,"window_id":"{id}","#),
                    1,
                );
                report(&kwin_for_bring, &payload).expect("ativação do script persistente")
            };
            assert!(
                !ask("{w2}"),
                "uma ativação de outra janela não recebe o pedido"
            );
            assert!(ask("{w1}"), "janela escolhida recebe o pedido");
            assert!(!ask("{w1}"), "o pedido é consumido uma vez");
            let payload =
                format!(r#"{{"token":"{tok}","req_id":"{req_id}","ok":true,"deferred":true}}"#);
            reply_from(&kwin_for_bring, &payload).expect("reply bring");
        });

        assert!(
            handle
                .activate_window("{w1}", true)
                .expect("ativação bring")
        );
        bringer.join().expect("bringer");

        // Id inválido é recusado antes de chamar o KWin.
        assert!(handle.activate_window("", false).is_err());
        assert!(handle.activate_window("a\nb", true).is_err());

        // Todos os scripts one-shot foram descarregados.
        let history = calls.list();
        assert!(
            history
                .iter()
                .filter(|c| c.starts_with("unload toolbox-kwin-op-"))
                .count()
                >= 3,
            "{history:?}"
        );
        drop(handle);
    }

    #[test]
    fn fake_kwin_unloads_oneshot_script_when_run_fails() {
        use std::sync::atomic::AtomicBool;

        struct FlakyScript {
            calls: Calls,
            fail_run: Arc<AtomicBool>,
        }

        #[zbus::interface(name = "org.kde.kwin.Script")]
        impl FlakyScript {
            #[zbus(name = "run")]
            fn run(&self) -> zbus::fdo::Result<()> {
                self.calls.push("run".into());
                if self.fail_run.load(Ordering::Acquire) {
                    Err(zbus::fdo::Error::Failed("falha simulada no run".into()))
                } else {
                    Ok(())
                }
            }
        }

        let bus = PrivateBus::start();
        let calls = Calls::default();
        let scripts = Arc::new(Mutex::new(Vec::new()));
        let fail_run = Arc::new(AtomicBool::new(false));
        let _kwin = Builder::address(bus.address.as_str())
            .expect("endereço")
            .method_timeout(CALL_TIMEOUT)
            .serve_at(
                "/Scripting",
                FakeScripting {
                    calls: calls.clone(),
                    scripts: Arc::clone(&scripts),
                },
            )
            .expect("Scripting")
            .serve_at(
                "/Scripting/Script7",
                FlakyScript {
                    calls: calls.clone(),
                    fail_run: Arc::clone(&fail_run),
                },
            )
            .expect("Script")
            .name(KWIN)
            .expect("nome do KWin")
            .build()
            .expect("KWin falso");

        let state_dir = tempfile::tempdir().expect("runtime falso");
        let state = state_dir.path().join(STATE_FILE);
        let (tx, _rx) = channel();
        let handle = KwinHandle::start(bus.connect(), tx, Some(state)).expect("ponte");

        // A partir daqui `run()` falha depois de `loadScript` ter carregado o one-shot.
        fail_run.store(true, Ordering::Release);
        assert!(handle.list_windows().is_err());
        assert!(
            calls
                .list()
                .iter()
                .any(|c| c.starts_with("unload toolbox-kwin-op-")),
            "script one-shot precisa ser descarregado mesmo se `run` falhar: {:?}",
            calls.list()
        );
        drop(handle);
    }

    #[test]
    fn fake_kwin_closes_by_internal_id_and_reports_closed_gone_or_still_open() {
        let bus = PrivateBus::start();
        let calls = Calls::default();
        let scripts = Arc::new(Mutex::new(Vec::new()));
        let kwin = bus.fake_kwin(&calls, &scripts);
        let state_dir = tempfile::tempdir().expect("runtime falso");
        let state = state_dir.path().join(STATE_FILE);
        let (tx, _rx) = channel();
        let handle = KwinHandle::start(bus.connect(), tx, Some(state)).expect("ponte");

        // Id inválido nem chega ao KWin.
        for id in ["", "  ", "a\nb"] {
            assert_eq!(
                handle.close_window(id).expect_err("id inválido").kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert_eq!(scripts.lock().expect("scripts").len(), 1, "só a ponte");

        // O KWin falso responde ao script `index` com `body` (sem resposta se `None`).
        let respond = |index: usize, body: Option<&'static str>| {
            let scripts = Arc::clone(&scripts);
            let kwin = kwin.clone();
            std::thread::spawn(move || {
                let deadline = Instant::now() + CALL_TIMEOUT;
                let script = loop {
                    let list = scripts.lock().expect("scripts");
                    if list.len() > index {
                        break list[index].clone();
                    }
                    drop(list);
                    assert!(Instant::now() < deadline, "script de fechar não carregou");
                    std::thread::sleep(Duration::from_millis(5));
                };
                // Pelo id interno, pedido normal de fechar, esperando a remoção; nunca o título.
                assert!(script.contains("const targetId = \"{w2}\";"), "id alvo");
                assert!(script.contains(".closeWindow()"));
                assert!(script.contains("workspace.windowRemoved.connect"));
                assert!(!script.contains("caption"), "nunca lê o título");
                if let Some(body) = body {
                    let payload = format!(
                        r#"{{"token":"{}","req_id":"{}",{body}}}"#,
                        token_of(&script),
                        req_id_of(&script)
                    );
                    reply_from(&kwin, &payload).expect("reply fechar");
                }
            })
        };

        let closer = respond(1, Some(r#""ok":true"#));
        assert_eq!(
            handle.close_window("{w2}").expect("fechar"),
            WindowClose::Closed
        );
        closer.join().expect("fechou");

        let gone = respond(2, Some(r#""ok":false"#));
        assert_eq!(
            handle.close_window("{w2}").expect("fechar"),
            WindowClose::Gone
        );
        gone.join().expect("não achou");

        // A janela perguntou "salvar?" e segue aberta: sem resposta no prazo.
        let asking = respond(3, None);
        assert_eq!(
            handle
                .close_window_with_timeout("{w2}", Duration::from_millis(120))
                .expect("pedido feito"),
            WindowClose::StillOpen
        );
        asking.join().expect("perguntou");
        assert!(
            calls
                .list()
                .iter()
                .filter(|c| c.starts_with("unload toolbox-kwin-op-"))
                .count()
                >= 3,
            "cada script de fechar é descarregado: {:?}",
            calls.list()
        );
        drop(handle);
    }

    #[test]
    fn fake_kwin_window_call_times_out_cleanly_and_unloads_script() {
        let bus = PrivateBus::start();
        let calls = Calls::default();
        let scripts = Arc::new(Mutex::new(Vec::new()));
        let _kwin = bus.fake_kwin(&calls, &scripts);
        let state_dir = tempfile::tempdir().expect("runtime falso");
        let state = state_dir.path().join(STATE_FILE);

        let (tx, _rx) = channel();
        let handle = KwinHandle::start(bus.connect(), tx, Some(state)).expect("ponte");
        let err = handle
            .list_windows_with_timeout(Duration::from_millis(120))
            .expect_err("sem resposta deve dar timeout");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            calls
                .list()
                .iter()
                .any(|c| c.starts_with("unload toolbox-kwin-op-")),
            "script temporário precisa ser descarregado mesmo em timeout: {:?}",
            calls.list()
        );
        drop(handle);
    }

    /// Exercita os dois seletores com janelas sintéticas no KWin virtual e D-Bus privado.
    #[test]
    #[ignore = "requer a sessão descartável documentada na Task 5 da leva 4"]
    fn live_mru_isolated() {
        use crate::overlay::{OpenMode, OverlayHandle};
        use toolbox_core::window_switcher::{
            AppMeta, build_thumbnail_menu, build_window_menu, mru_previous_path,
        };
        use toolbox_core::{Action, AimSource, MenuOutcome};
        use toolbox_radial::thumbnail_layout::ThumbnailLayout;

        let runtime = std::env::var_os("TOOLBOX_MRU_RUNTIME").expect("runtime privado");
        assert_eq!(std::env::var_os("XDG_RUNTIME_DIR").as_ref(), Some(&runtime));
        let bus = format!("unix:path={}/mru-bus", Path::new(&runtime).display());
        assert_eq!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .unwrap()
                .split(',')
                .next(),
            Some(bus.as_str())
        );
        assert_eq!(std::env::var("WAYLAND_DISPLAY").as_deref(), Ok("mru-wl"));
        let size = std::env::var("TOOLBOX_MRU_SIZE").expect("tamanho virtual");
        let (width, height) = size.split_once('x').expect("largura x altura");
        let (width, height): (f32, f32) = (width.parse().unwrap(), height.parse().unwrap());
        let other_activity = std::env::var("TOOLBOX_MRU_OTHER_ACTIVITY").expect("outra Atividade");

        let (tx, events) = channel();
        let handle = KwinHandle::spawn(tx.clone()).expect("ponte KWin");
        let (probe_tx, rx) = channel();
        let connection = Builder::session()
            .and_then(|b| b.serve_at("/probe", Probe(probe_tx)))
            .and_then(|b| b.name("dev.toolbox.Probe"))
            .and_then(Builder::build)
            .expect("sonda");
        let mut seq = 0;
        let mut run = |body: &str| {
            seq += 1;
            probe(&connection, &rx, seq, body)
        };

        let fixture = handle.list_windows().expect("janelas da fixture");
        assert_eq!(fixture.len(), 4);
        let ids: [String; 4] = std::array::from_fn(|index| {
            fixture
                .iter()
                .find(|w| w.title == format!("ToolBox Spike {index}"))
                .expect("janela sintética")
                .id
                .clone()
        });
        let find = |i: usize| {
            let id = serde_json::to_string(&ids[i]).unwrap();
            format!("workspace.windowList().find(w => String(w.internalId) === {id})")
        };
        let list = |order: &[usize]| {
            let windows = handle.list_windows().expect("lista por foco");
            let indices: Vec<_> = windows
                .iter()
                .map(|w| ids.iter().position(|id| id == &w.id).unwrap())
                .collect();
            assert_eq!(indices, order);
            assert!(windows[0].active);
            windows
        };
        let focus = |i: usize| {
            assert!(handle.activate_window(&ids[i], false).expect("foco"));
            assert!(
                handle
                    .list_windows()
                    .expect("foco confirmado")
                    .first()
                    .is_some_and(|w| w.active && w.id == ids[i])
            );
        };

        for i in [1, 3, 0, 2] {
            focus(i);
        }
        assert_eq!(
            run(&format!(
                "const w = {}; workspace.raiseWindow(w); const s = workspace.stackingOrder; \
                 note(s[s.length - 1] === w && workspace.activeWindow !== w);",
                find(1)
            )),
            "true"
        );
        let windows = list(&[2, 0, 3, 1]);
        let meta = |_: &OpenWindow| AppMeta {
            name: "Fixture".into(),
            icon: None,
        };
        let apps = build_window_menu(&windows, meta).unwrap();
        let thumbnails = build_thumbnail_menu(&windows, meta).unwrap();
        for (i, expected) in [2, 0, 3, 1].into_iter().enumerate() {
            for (menu, path) in [(&apps, vec![0, i]), (&thumbnails, vec![i])] {
                assert_eq!(
                    menu.item_at(&path).unwrap().action,
                    Some(Action::FocusWindow {
                        id: ids[expected].clone()
                    })
                );
            }
        }
        println!("MRU {size} Apps e janelas / Miniaturas: 2,0,3,1; topo da pilha: 1");

        let overlay = OverlayHandle::spawn(tx).expect("overlay");
        let wayland = wayland_client::Connection::connect_to_env().expect("Wayland virtual");
        let (globals, mut queue) = registry_queue_init::<TabboxInput>(&wayland).unwrap();
        let pointer: OrgKdeKwinFakeInput = globals.bind(&queue.handle(), 4..=4, ()).unwrap();
        pointer.authenticate("ToolBox".into(), "Autoteste no KWin virtual".into());
        pointer.pointer_motion_absolute(8.0, 8.0);
        queue.roundtrip(&mut TabboxInput).unwrap();

        let select = |menu: &toolbox_core::Menu, generation, expected_path, expected_window| {
            let deadline = Instant::now() + CALL_TIMEOUT;
            loop {
                let event = events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("seleção no overlay");
                if let DaemonEvent::Menu {
                    generation: g,
                    outcome,
                } = event
                    && g == generation
                {
                    assert_eq!(outcome, MenuOutcome::Selected(expected_path));
                    let MenuOutcome::Selected(path) = outcome else {
                        unreachable!()
                    };
                    let Some(Action::FocusWindow { id }) = &menu.item_at(&path).unwrap().action
                    else {
                        panic!("esperava foco de janela")
                    };
                    assert_eq!(id, &ids[expected_window]);
                    assert!(
                        handle
                            .activate_window(id, false)
                            .expect("foco após seleção")
                    );
                    break;
                }
            }
        };

        assert!(overlay.mru_open(
            apps.clone(),
            OpenMode::HeldPushOut,
            None,
            1,
            mru_previous_path(&apps, &windows),
        ));
        overlay.release_held();
        select(&apps, 1, vec![0, 1], 0);
        let windows = list(&[0, 2, 3, 1]);
        println!("MRU {size} soltura da roda: 0,2,3,1");

        let thumbnails = build_thumbnail_menu(&windows, meta).unwrap();
        assert!(overlay.mru_open(
            thumbnails.clone(),
            OpenMode::HeldThumbnails,
            None,
            2,
            mru_previous_path(&thumbnails, &windows),
        ));
        // Espera além do prazo de entrada para verificar que a surface continua aberta.
        std::thread::sleep(Duration::from_millis(500));
        let (x, y) = ThumbnailLayout::new(width, height, 4).center(3);
        pointer.pointer_motion_absolute(f64::from(x), f64::from(y));
        queue.roundtrip(&mut TabboxInput).unwrap();
        pointer.button(0x110, 1);
        pointer.button(0x110, 0);
        queue.roundtrip(&mut TabboxInput).unwrap();
        select(&thumbnails, 2, vec![3], 1);
        list(&[1, 0, 2, 3]);
        println!("MRU {size} clique no quarto cartão: 1,0,2,3");

        let activity = serde_json::to_string(&other_activity).unwrap();
        assert_eq!(
            run(&format!(
                "const a = {}; const d = {}; const all = {};
                 workspace.createDesktop(1, 'Fixture');
                 d.desktops = [workspace.desktops[1]]; a.activities = [{activity}];
                 all.onAllDesktops = true;
                 note(a.activities.indexOf({activity}) !== -1 && a.activities[0] !== workspace.currentActivity
                     && d.desktops[0] !== workspace.currentDesktop && all.onAllDesktops);",
                find(2),
                find(3),
                find(0)
            )),
            "true"
        );
        let windows = list(&[1, 0]);
        println!("MRU {size} outra Atividade e área excluídas: 1,0");

        // Desfecho do seletor `generation` (os de outras gerações são ignorados).
        let outcome = |generation: u64| {
            let deadline = Instant::now() + CALL_TIMEOUT;
            loop {
                let event = events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("desfecho do seletor");
                if let DaemonEvent::Menu {
                    generation: g,
                    outcome,
                } = event
                    && g == generation
                {
                    return outcome;
                }
            }
        };
        let window_at = |menu: &toolbox_core::Menu, path: &[usize]| match &menu
            .item_at(path)
            .expect("item")
            .action
        {
            Some(Action::FocusWindow { id }) => id.clone(),
            other => panic!("esperava janela, veio {other:?}"),
        };

        // Controle (os mesmos comandos que o gamepad manda): o D-pad destaca um cartão e X pede
        // para fechar a janela dele; o seletor segue aberto e recebe a lista nova numa geração
        // nova; B sai sem escolher.
        let thumbnails = build_thumbnail_menu(&windows, meta).unwrap();
        assert!(overlay.pad_switcher_open(thumbnails.clone(), OpenMode::HeldThumbnails, None, 3));
        std::thread::sleep(Duration::from_millis(500));
        overlay.pad_aim(1.0, 0.0, AimSource::Dpad);
        overlay.pad_shortcut(0x133);
        let MenuOutcome::CloseWindow(path) = outcome(3) else {
            panic!("X devia pedir para fechar")
        };
        let closing = window_at(&thumbnails, &path);
        assert_eq!(
            handle.close_window(&closing).expect("fechar"),
            WindowClose::Closed
        );
        let windows = handle.list_windows().expect("lista após fechar");
        assert_eq!(windows.len(), 1, "a janela fechada some da lista");
        assert_ne!(windows[0].id, closing);
        let remaining = windows[0].id.clone();
        let renewed = build_thumbnail_menu(&windows, meta).unwrap();
        assert!(overlay.update_switcher(renewed, 3, 4));
        // X logo depois da lista nova (toque duplo): a carência não deixa fechar a janela que
        // passou a ocupar o cartão em foco. O próximo desfecho da geração 4 é o do B.
        overlay.pad_shortcut(0x133);
        overlay.pad_cancel();
        assert_eq!(outcome(4), MenuOutcome::Cancelled, "B sai sem escolher");
        println!(
            "MRU {size} controle: X fechou uma janela, lista nova com 1, X duplo ignorado, B saiu"
        );

        // Lista nova que não pode ser mostrada: o seletor fecha na geração nova, e a sessão
        // velha não fica na tela (um B depois não gera o `Cancelled` dela).
        let thumbnails = build_thumbnail_menu(&windows, meta).unwrap();
        assert!(overlay.pad_switcher_open(thumbnails, OpenMode::HeldThumbnails, None, 10));
        std::thread::sleep(Duration::from_millis(500));
        assert!(overlay.update_switcher(toolbox_core::Menu { items: vec![] }, 10, 11));
        assert_eq!(outcome(11), MenuOutcome::Cancelled);
        overlay.pad_cancel();
        let quiet_until = Instant::now() + Duration::from_millis(400);
        while let Ok(event) =
            events.recv_timeout(quiet_until.saturating_duration_since(Instant::now()))
        {
            if let DaemonEvent::Menu { generation, .. } = event {
                assert_ne!(generation, 10, "a sessão velha ficou aberta");
            }
        }
        println!("MRU {size} lista inválida: seletor fechado na geração nova");

        // Mouse: botão direito fora de um cartão não faz nada; sobre o cartão, fecha a janela.
        // A lista esvazia e o seletor fecha.
        let thumbnails = build_thumbnail_menu(&windows, meta).unwrap();
        assert!(overlay.mru_open(thumbnails.clone(), OpenMode::HeldThumbnails, None, 5, None));
        std::thread::sleep(Duration::from_millis(500));
        pointer.pointer_motion_absolute(8.0, 8.0);
        queue.roundtrip(&mut TabboxInput).unwrap();
        pointer.button(0x111, 1);
        pointer.button(0x111, 0);
        queue.roundtrip(&mut TabboxInput).unwrap();
        let (x, y) = ThumbnailLayout::new(width, height, 1).center(0);
        pointer.pointer_motion_absolute(f64::from(x), f64::from(y));
        queue.roundtrip(&mut TabboxInput).unwrap();
        pointer.button(0x111, 1);
        pointer.button(0x111, 0);
        queue.roundtrip(&mut TabboxInput).unwrap();
        assert_eq!(
            outcome(5),
            MenuOutcome::CloseWindow(vec![0]),
            "o clique fora do cartão não fez nada; sobre ele, fechar"
        );
        assert_eq!(window_at(&thumbnails, &[0]), remaining);
        assert_eq!(
            handle.close_window(&remaining).expect("fechar"),
            WindowClose::Closed
        );
        assert!(handle.list_windows().expect("lista vazia").is_empty());
        // Lista vazia: o daemon fecha o seletor.
        overlay.close();
        assert_eq!(outcome(5), MenuOutcome::Cancelled);
        // Fechar de novo uma janela que já sumiu não fecha nada.
        assert_eq!(
            handle.close_window(&remaining).expect("fechar"),
            WindowClose::Gone
        );
        println!("MRU {size} mouse: botão direito fechou a última janela; seletor fechado");
    }

    /// Lista janelas abertas na sessão KWin real (somente leitura; imprime apenas contagem e
    /// app_ids/desktopFileNames, NUNCA títulos).
    /// Executar manualmente:
    /// timeout 15 cargo test -p toolbox-linux kwin::tests::live_list_windows -- --ignored --exact --nocapture
    #[test]
    #[ignore = "requer sessão KWin real; somente leitura"]
    fn live_list_windows() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let handle = KwinHandle::spawn(tx).expect("KWin real");
        let windows = handle.list_windows().expect("listar janelas");
        println!("KWIN_WINDOWS count={}", windows.len());
        for w in &windows {
            println!(
                "  app_id={} desktop_file={} minimized={} active={}",
                w.app_id, w.desktop_file, w.minimized, w.active
            );
        }
        drop(handle);
    }
}
