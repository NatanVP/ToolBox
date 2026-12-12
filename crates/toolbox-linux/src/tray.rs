//! Ícone na bandeja: StatusNotifierItem (`org.kde.StatusNotifierItem`) + menu
//! `com.canonical.dbusmenu`, servidos com zbus (executor async-io, sem Tokio).
//!
//! Por que não o crate `ksni`: as versões atuais dependem de Tokio (proibido pela D9) e o zbus já é
//! dependência da ponte KWin. As duas interfaces são pequenas e cabem aqui.
//!
//! O ícone é sempre o do ToolBox (nome [`crate::app_icon::NAME`] no tema, com os PNGs embutidos
//! como `IconPixmap` de reserva); o estado (pausado, desligado, trabalhando) vai por cima como
//! `OverlayIconName` e na dica. O menu reflete o estado ([`TrayState`]); os cliques viram
//! `DaemonEvent::Ctl`.
//! Dois avisos independentes aparecem na linha de status e na dica: o da configuração recusada
//! ([`TrayHandle::set_warning`]) e o do ditado ([`Notice`], por um [`TrayNotifier`] que outras
//! threads guardam), como "reescrevendo via local" ou "provedor indisponível".
//! "Configurações" abre o processo separado pelo Launcher (argv, sem shell). Qualquer falha do
//! D-Bus vira `IntegrationError` e log: a bandeja some, o daemon segue.
//!
//! Sem polling: uma thread dorme no canal de comandos; o executor do zbus atende as chamadas e
//! observa o `StatusNotifierWatcher` para se registrar de novo quando o plasmashell reinicia.
//!
//! A partida nunca espera o host da bandeja: o registro acontece na thread da bandeja, e toda
//! chamada D-Bus desta conexão tem prazo de [`DBUS_DEADLINE`]. Um watcher travado só gera
//! `IntegrationError`; o daemon já está no laço principal.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Instant;

use futures_lite::StreamExt;
use toolbox_core::{CtlCommand, DaemonEvent};
use zbus::blocking::{Connection, connection::Builder};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const SOURCE: &str = "tray";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// Prazo de cada chamada D-Bus da bandeja (conexão, nome e registro no watcher).
pub const DBUS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(3);
/// Ícone de atenção (SNI `NeedsAttention`) enquanto houver aviso.
const WARNING_ICON: &str = "dialog-warning";
/// Ícone enquanto a IA ou uma ferramenta lenta trabalha (Breeze, `status/`).
const BUSY_ICON: &str = "process-working-symbolic";

/// Estado mostrado na bandeja. A pausa manual tem precedência sobre o bloqueio pela janela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    /// Gestos ligados.
    Active,
    /// Pausado pelo usuário (`ctl pause` ou pelo menu).
    Paused,
    /// Desligado pela janela ativa (tela cheia ou app excluído).
    Blocked,
}

impl TrayState {
    /// Sobreposição do estado no ícone do ToolBox; vazio = nenhuma (ativo).
    fn overlay(self) -> &'static str {
        match self {
            TrayState::Active => "",
            TrayState::Paused => "media-playback-paused",
            TrayState::Blocked => "dialog-cancel",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            TrayState::Active => "Ativo",
            TrayState::Paused => "Pausado",
            TrayState::Blocked => "Desligado nesta janela (tela cheia ou app excluído)",
        }
    }
}

/// Aviso do ditado (reescrita em andamento, provedor indisponível, ditado recusado). Curto e
/// sem conteúdo: nunca o texto ditado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    /// Pede atenção (ícone de aviso, `NeedsAttention`); `false` = só informa.
    pub attention: bool,
}

/// Tudo o que a bandeja mostra.
#[derive(Debug, Clone, PartialEq, Eq)]
struct View {
    state: TrayState,
    /// Configuração recusada.
    warning: Option<String>,
    notice: Option<Notice>,
    /// Rótulo do trabalho em andamento (o mesmo da pílula), nunca conteúdo.
    busy: Option<String>,
}

impl View {
    fn attention(&self) -> bool {
        self.warning.is_some() || self.notice.as_ref().is_some_and(|n| n.attention)
    }

    /// Ícone normal (fora do `NeedsAttention`): sempre o do ToolBox.
    fn icon(&self) -> &'static str {
        crate::app_icon::NAME
    }

    /// Sobreposição: trabalhando ou o do estado; vazio = nenhuma.
    fn overlay(&self) -> &'static str {
        if self.busy.is_some() {
            BUSY_ICON
        } else {
            self.state.overlay()
        }
    }

    /// Avisos em uma linha: o trabalho em andamento, depois a configuração.
    fn extra(&self) -> Option<String> {
        let notices = self.notices();
        match (self.busy.clone(), notices) {
            (Some(b), Some(n)) => Some(format!("{b} — {n}")),
            (b, n) => b.or(n),
        }
    }

    /// Avisos da configuração e do ditado: o da configuração primeiro.
    fn notices(&self) -> Option<String> {
        let warning = self.warning.as_ref().map(|w| format!("⚠ {w}"));
        let notice = self.notice.as_ref().map(|n| {
            if n.attention {
                format!("⚠ {}", n.text)
            } else {
                n.text.clone()
            }
        });
        match (warning, notice) {
            (Some(w), Some(n)) => Some(format!("{w} — {n}")),
            (w, n) => w.or(n),
        }
    }
}

// ================================================================================ modelo puro

/// Itens do menu (os ids do dbusmenu; 0 é a raiz).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Status = 1,
    TogglePause = 2,
    OpenMenu = 3,
    Reload = 4,
    EditConfig = 5,
    Separator = 6,
    Quit = 7,
    /// Inicia (modo padrão) ou para o ditado começado por aqui ou pelo `ctl`.
    Dictate = 8,
    /// Janela do histórico de clipboard.
    ClipHistory = 9,
}

const ENTRIES: [Entry; 9] = [
    Entry::Status,
    Entry::TogglePause,
    Entry::OpenMenu,
    Entry::Dictate,
    Entry::ClipHistory,
    Entry::Reload,
    Entry::EditConfig,
    Entry::Separator,
    Entry::Quit,
];

impl Entry {
    fn from_id(id: i32) -> Option<Entry> {
        ENTRIES.into_iter().find(|e| *e as i32 == id)
    }

    fn label(self, state: TrayState) -> String {
        match self {
            Entry::Status => format!("ToolBox: {}", state.describe()),
            Entry::TogglePause if state == TrayState::Paused => "Retomar".into(),
            Entry::TogglePause => "Pausar".into(),
            Entry::OpenMenu => "Abrir menu radial".into(),
            Entry::Dictate => "Ditado (iniciar/parar)".into(),
            Entry::ClipHistory => "Área de transferência".into(),
            Entry::Reload => "Recarregar configuração".into(),
            Entry::EditConfig => "Configurações".into(),
            Entry::Separator => String::new(),
            Entry::Quit => "Sair".into(),
        }
    }

    fn icon(self, state: TrayState) -> Option<&'static str> {
        match self {
            Entry::TogglePause if state == TrayState::Paused => Some("media-playback-start"),
            Entry::TogglePause => Some("media-playback-pause"),
            Entry::OpenMenu => Some("view-list-icons"),
            Entry::Dictate => Some("audio-input-microphone"),
            Entry::ClipHistory => Some("klipper"),
            Entry::Reload => Some("view-refresh"),
            Entry::EditConfig => Some("document-edit"),
            Entry::Quit => Some("application-exit"),
            Entry::Status | Entry::Separator => None,
        }
    }
}

/// O que um clique faz.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Click {
    Ctl(CtlCommand),
    EditConfig,
}

fn click(entry: Entry, state: TrayState) -> Option<Click> {
    match entry {
        Entry::TogglePause if state == TrayState::Paused => Some(Click::Ctl(CtlCommand::Resume)),
        // Bloqueado pela janela continua podendo ser pausado à mão (os motivos se combinam).
        Entry::TogglePause => Some(Click::Ctl(CtlCommand::Pause)),
        Entry::OpenMenu => Some(Click::Ctl(CtlCommand::OpenMenu)),
        Entry::Dictate => Some(Click::Ctl(CtlCommand::DictateToggle)),
        Entry::ClipHistory => Some(Click::Ctl(CtlCommand::ClipHistory)),
        Entry::Reload => Some(Click::Ctl(CtlCommand::ReloadConfig)),
        Entry::EditConfig => Some(Click::EditConfig),
        Entry::Quit => Some(Click::Ctl(CtlCommand::Quit)),
        Entry::Status | Entry::Separator => None,
    }
}

/// Linha de status do menu: o estado e, se houver, os avisos.
fn status_label(view: &View) -> String {
    match view.extra() {
        Some(extra) => format!("{} — {extra}", Entry::Status.label(view.state)),
        None => Entry::Status.label(view.state),
    }
}

fn props(entry: Entry, view: &View) -> HashMap<String, OwnedValue> {
    let state = view.state;
    let mut m: HashMap<String, OwnedValue> = HashMap::new();
    let mut put = |k: &str, v: Value<'_>| {
        if let Ok(v) = OwnedValue::try_from(v) {
            m.insert(k.to_owned(), v);
        }
    };
    if entry == Entry::Separator {
        put("type", Value::from("separator"));
        return m;
    }
    if entry == Entry::Status {
        put("label", Value::from(status_label(view)));
    } else {
        put("label", Value::from(entry.label(state)));
    }
    match entry {
        Entry::Status if view.attention() => put("icon-name", Value::from(WARNING_ICON)),
        _ => {
            if let Some(icon) = entry.icon(state) {
                put("icon-name", Value::from(icon));
            }
        }
    }
    if entry == Entry::Status {
        put("enabled", Value::from(false));
    }
    m
}

type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);
/// `(largura, altura, ARGB32)` do SNI, em ordem de rede (A, R, G, B por pixel).
type Pixmap = (i32, i32, Vec<u8>);

/// O ícone do ToolBox embutido, em todos os tamanhos, para o host da bandeja usar quando o tema
/// não acha o nome. Decodificado uma vez só.
fn app_pixmaps() -> Vec<Pixmap> {
    static PIXMAPS: std::sync::OnceLock<Vec<Pixmap>> = std::sync::OnceLock::new();
    PIXMAPS
        .get_or_init(|| {
            crate::app_icon::EMBEDDED
                .iter()
                .filter_map(|&size| crate::app_icon::rgba(size))
                .map(|icon| {
                    let argb = icon
                        .pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|p| [p[3], p[0], p[1], p[2]])
                        .collect();
                    (icon.width as i32, icon.height as i32, argb)
                })
                .collect()
        })
        .clone()
}
/// `ToolTip` do SNI: (ícone, pixmaps, título, texto).
type ToolTip = (String, Vec<Pixmap>, String, String);

fn layout(view: &View) -> Layout {
    let children = ENTRIES
        .iter()
        .filter_map(|&e| {
            let child: (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>) =
                (e as i32, props(e, view), Vec::new());
            OwnedValue::try_from(Value::from(zbus::zvariant::Structure::from(child))).ok()
        })
        .collect();
    let mut root = HashMap::new();
    if let Ok(v) = OwnedValue::try_from(Value::from("submenu")) {
        root.insert("children-display".to_owned(), v);
    }
    (0, root, children)
}

// ============================================================================ estado comum

#[derive(Debug)]
struct Inner {
    state: TrayState,
    /// Aviso para o usuário (configuração recusada); `None` = nada a avisar.
    warning: Option<String>,
    /// Aviso do ditado.
    notice: Option<Notice>,
    busy: Option<String>,
    revision: u32,
}

#[derive(Debug, Clone)]
struct Shared {
    inner: Arc<Mutex<Inner>>,
    tx: Sender<DaemonEvent>,
    config_path: PathBuf,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Só um enum e um contador: um panic com o lock na mão não deixa estado inválido.
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn state(&self) -> TrayState {
        self.lock().state
    }

    fn view(&self) -> View {
        let inner = self.lock();
        View {
            state: inner.state,
            warning: inner.warning.clone(),
            notice: inner.notice.clone(),
            busy: inner.busy.clone(),
        }
    }

    fn error(&self, message: impl Into<String>) {
        let message = message.into();
        tracing::warn!(source = SOURCE, %message, "bandeja");
        let _ = self.tx.send(DaemonEvent::IntegrationError {
            source: SOURCE,
            message,
        });
    }

    fn clicked(&self, id: i32) {
        let Some(entry) = Entry::from_id(id) else {
            return;
        };
        match click(entry, self.state()) {
            Some(Click::Ctl(c)) => {
                tracing::info!(cmd = ?c, "comando pela bandeja");
                let _ = self.tx.send(DaemonEvent::Ctl(c));
            }
            Some(Click::EditConfig) => self.edit_config(),
            None => {}
        }
    }

    fn edit_config(&self) {
        let result = crate::actions::settings_command(Some(&self.config_path))
            .and_then(|cmd| crate::actions::Launcher::from_env().spawn(cmd));
        if let Err(e) = result {
            self.error(format!("configurações: {:?}", e.kind()));
        }
    }
}

// ==================================================================== interfaces D-Bus

#[derive(Debug)]
struct Item(Shared);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "toolbox"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "ToolBox"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        if self.0.view().attention() {
            "NeedsAttention"
        } else {
            "Active"
        }
    }
    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }
    #[zbus(property)]
    fn icon_name(&self) -> String {
        self.0.view().icon().to_owned()
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        app_pixmaps()
    }
    #[zbus(property)]
    fn overlay_icon_name(&self) -> String {
        self.0.view().overlay().to_owned()
    }
    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        WARNING_ICON
    }
    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        tool_tip(&self.0.view())
    }
    /// Clique esquerdo também abre o menu (não há janela principal).
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).unwrap_or_default()
    }

    fn activate(&self, _x: i32, _y: i32) {}
    fn secondary_activate(&self, _x: i32, _y: i32) {}
    fn context_menu(&self, _x: i32, _y: i32) {}
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_overlay_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

fn tool_tip(view: &View) -> ToolTip {
    let icon = if view.attention() {
        WARNING_ICON
    } else if !view.overlay().is_empty() {
        view.overlay()
    } else {
        view.icon()
    };
    let text = match view.extra() {
        Some(extra) => format!("{}\n{extra}", view.state.describe()),
        None => view.state.describe().to_owned(),
    };
    (icon.to_owned(), Vec::new(), "ToolBox".to_owned(), text)
}

#[derive(Debug)]
struct DbusMenu(Shared);

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, Layout) {
        let revision = self.0.lock().revision;
        let view = self.0.view();
        if parent_id == 0 {
            (revision, layout(&view))
        } else {
            // Os itens não têm filhos.
            let props = Entry::from_id(parent_id)
                .map(|e| props(e, &view))
                .unwrap_or_default();
            (revision, (parent_id, props, Vec::new()))
        }
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let view = self.0.view();
        let wanted: Vec<Entry> = if ids.is_empty() {
            ENTRIES.to_vec()
        } else {
            ids.into_iter().filter_map(Entry::from_id).collect()
        };
        wanted
            .into_iter()
            .map(|e| (e as i32, props(e, &view)))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let view = self.0.view();
        Entry::from_id(id)
            .and_then(|e| props(e, &view).remove(&name))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("propriedade desconhecida".into()))
    }

    fn event(&self, id: i32, event_id: &str, _data: Value<'_>, _timestamp: u32) {
        if event_id == "clicked" {
            self.0.clicked(id);
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event_id, _, _) in &events {
            if event_id == "clicked" {
                self.0.clicked(*id);
            }
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

// ================================================================================== handle

#[derive(Debug)]
enum Cmd {
    State(TrayState),
    Warning(Option<String>),
    Notice(Option<Notice>),
    /// Rótulo do trabalho e o prazo em que a bandeja o tira sozinha.
    Busy(Option<(String, Instant)>),
    Stop,
}

/// Ícone na bandeja. Some no `Drop` (a conexão é fechada e o host remove o item).
#[derive(Debug)]
pub struct TrayHandle {
    cmds: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

impl TrayHandle {
    /// Publica o ícone. `config_path` é passado à janela de configurações. Falha se não
    /// houver barramento de sessão; sem host de bandeja (watcher), só avisa e espera ele aparecer.
    pub fn spawn(tx: Sender<DaemonEvent>, config_path: PathBuf) -> io::Result<Self> {
        let shared = Shared {
            inner: Arc::new(Mutex::new(Inner {
                state: TrayState::Active,
                warning: None,
                notice: None,
                busy: None,
                revision: 1,
            })),
            tx,
            config_path,
        };
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let conn = Builder::session()
            .map(|b| b.method_timeout(DBUS_DEADLINE))
            .and_then(|b| b.name(name.as_str()))
            .and_then(|b| b.serve_at(ITEM_PATH, Item(shared.clone())))
            .and_then(|b| b.serve_at(MENU_PATH, DbusMenu(shared.clone())))
            .and_then(Builder::build)
            .map_err(|e| io::Error::other(format!("D-Bus da bandeja: {e}")))?;
        // Reinício do plasmashell: o novo watcher não conhece o item; registrar de novo.
        conn.inner()
            .executor()
            .spawn(
                watch_watcher(conn.inner().clone(), name.clone(), shared.clone()),
                "toolbox-tray-watcher",
            )
            .detach();
        let (cmds, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("toolbox-tray".into())
            .spawn(move || {
                // Fora da thread principal e com prazo: um watcher lento só atrasa o ícone.
                register(&conn, &name, &shared);
                run(conn, rx, shared);
            })?;
        Ok(TrayHandle {
            cmds,
            thread: Some(thread),
        })
    }

    /// Troca o ícone, a dica e o rótulo Pausar/Retomar.
    pub fn set_state(&self, state: TrayState) {
        let _ = self.cmds.send(Cmd::State(state));
    }

    /// Mostra um aviso (ícone de atenção, dica e linha de status) ou o limpa com `None`. O texto
    /// deve ser curto e sem conteúdo sensível: só o tipo do erro e a linha/campo.
    pub fn set_warning(&self, warning: Option<String>) {
        let _ = self.cmds.send(Cmd::Warning(warning));
    }

    /// Canal para o aviso do ditado, usável de qualquer thread (o hook e a reescrita não passam
    /// pelo laço principal). Deixa de ter efeito quando a bandeja some.
    pub fn notifier(&self) -> TrayNotifier {
        TrayNotifier(self.cmds.clone())
    }
}

/// Mostra ou limpa o [`Notice`] do ditado. Ver [`TrayHandle::notifier`].
#[derive(Debug, Clone)]
pub struct TrayNotifier(Sender<Cmd>);

impl TrayNotifier {
    pub fn set_notice(&self, notice: Option<Notice>) {
        let _ = self.0.send(Cmd::Notice(notice));
    }

    /// Troca o ícone e põe `label` (fixo, nunca conteúdo) na dica enquanto houver trabalho;
    /// `None` quando ele acaba. `until`: prazo em que a bandeja volta ao normal sozinha mesmo
    /// sem o fim chegar (o mesmo da pílula, [`crate::overlay::PILL_MAX`]).
    pub fn set_busy(&self, busy: Option<(&str, Instant)>) {
        let _ = self.0.send(Cmd::Busy(
            busy.map(|(label, until)| (label.to_owned(), until)),
        ));
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        let _ = self.cmds.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn register(conn: &Connection, name: &str, shared: &Shared) {
    let r = conn.call_method(
        Some(WATCHER),
        "/StatusNotifierWatcher",
        Some(WATCHER),
        "RegisterStatusNotifierItem",
        &(name,),
    );
    match r {
        Ok(_) => tracing::info!("ícone registrado na bandeja"),
        // Sem host agora; `watch_watcher` registra quando ele aparecer.
        Err(e) => shared.error(format!("sem host de bandeja (StatusNotifierWatcher): {e}")),
    }
}

async fn watch_watcher(conn: zbus::Connection, name: String, shared: Shared) {
    let changes = async {
        let bus = zbus::fdo::DBusProxy::new(&conn).await?;
        bus.receive_name_owner_changed_with_args(&[(0, WATCHER)])
            .await
    };
    let Ok(mut changes) = changes.await else {
        shared.error("não foi possível observar o host da bandeja");
        return;
    };
    while let Some(signal) = changes.next().await {
        let Ok(args) = signal.args() else { continue };
        if args.new_owner().is_none() {
            continue;
        }
        let r = conn
            .call_method(
                Some(WATCHER),
                "/StatusNotifierWatcher",
                Some(WATCHER),
                "RegisterStatusNotifierItem",
                &(name.as_str(),),
            )
            .await;
        match r {
            Ok(_) => tracing::info!("host da bandeja reiniciado; ícone registrado de novo"),
            Err(e) => shared.error(format!("registro na bandeja: {e}")),
        }
    }
}

/// Rótulo de trabalho que vale em `now` e o prazo a esperar: um prazo vencido não mostra nada.
fn busy_at(busy: Option<(String, Instant)>, now: Instant) -> (Option<String>, Option<Instant>) {
    match busy {
        Some((label, until)) if now < until => (Some(label), Some(until)),
        _ => (None, None),
    }
}

/// Próximo pedido. Com trabalho na bandeja, espera no máximo até o prazo dele (sem timer
/// periódico: um `recv_timeout` só enquanto o prazo está pendente) e, vencido, devolve o fim
/// do trabalho. `None`: o canal fechou.
fn next_cmd(rx: &Receiver<Cmd>, busy_until: Option<Instant>) -> Option<Cmd> {
    let Some(until) = busy_until else {
        return rx.recv().ok();
    };
    match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        Ok(cmd) => Some(cmd),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            tracing::info!("trabalho na bandeja passou do prazo; ícone devolvido");
            Some(Cmd::Busy(None))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => None,
    }
}

fn run(conn: Connection, rx: Receiver<Cmd>, shared: Shared) {
    let mut busy_until = None;
    while let Some(cmd) = next_cmd(&rx, busy_until) {
        let update = |f: &mut dyn FnMut(&mut Inner) -> bool| {
            let mut inner = shared.lock();
            if !f(&mut inner) {
                return None;
            }
            inner.revision = inner.revision.wrapping_add(1);
            let attention = View {
                state: inner.state,
                warning: inner.warning.clone(),
                notice: inner.notice.clone(),
                busy: inner.busy.clone(),
            }
            .attention();
            Some((inner.revision, attention))
        };
        let changed = match cmd {
            Cmd::Stop => break,
            Cmd::State(s) => update(&mut |inner| {
                let changed = inner.state != s;
                inner.state = s;
                changed
            }),
            Cmd::Warning(w) => update(&mut |inner| {
                let changed = inner.warning != w;
                inner.warning = w.clone();
                changed
            }),
            Cmd::Notice(n) => update(&mut |inner| {
                let changed = inner.notice != n;
                inner.notice = n.clone();
                changed
            }),
            Cmd::Busy(b) => {
                let (b, until) = busy_at(b, Instant::now());
                busy_until = until;
                update(&mut |inner| {
                    let changed = inner.busy != b;
                    inner.busy = b.clone();
                    changed
                })
            }
        };
        if let Some((revision, attention)) = changed
            && let Err(e) = emit_changes(&conn, revision, attention)
        {
            shared.error(format!("atualizar a bandeja: {e}"));
        }
    }
    // `conn` cai aqui: o nome sai do barramento e o host remove o ícone.
}

fn emit_changes(conn: &Connection, revision: u32, attention: bool) -> zbus::Result<()> {
    let item = SignalEmitter::new(conn.inner(), ITEM_PATH)?;
    let menu = SignalEmitter::new(conn.inner(), MENU_PATH)?;
    let status = if attention {
        "NeedsAttention"
    } else {
        "Active"
    };
    zbus::block_on(async {
        Item::new_icon(&item).await?;
        Item::new_overlay_icon(&item).await?;
        Item::new_tool_tip(&item).await?;
        Item::new_status(&item, status).await?;
        DbusMenu::layout_updated(&menu, revision, 0).await
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(state: TrayState, warning: Option<&str>) -> View {
        View {
            state,
            warning: warning.map(String::from),
            notice: None,
            busy: None,
        }
    }

    #[test]
    fn busy_has_a_deadline_and_the_wait_ends_there() {
        let now = Instant::now();
        let later = now + std::time::Duration::from_secs(90);
        assert_eq!(
            busy_at(Some(("Corrigindo…".into(), later)), now),
            (Some("Corrigindo…".into()), Some(later))
        );
        assert_eq!(
            busy_at(Some(("Corrigindo…".into(), now)), now),
            (None, None)
        );
        assert_eq!(busy_at(None, now), (None, None));
        // Prazo vencido sem pedido: a espera devolve o fim do trabalho, sem bloquear.
        let (tx, rx) = mpsc::channel();
        assert!(matches!(next_cmd(&rx, Some(now)), Some(Cmd::Busy(None))));
        // Pedido na fila: ele vem antes; canal fechado: fim do laço.
        tx.send(Cmd::Stop).expect("envia");
        assert!(matches!(next_cmd(&rx, Some(later)), Some(Cmd::Stop)));
        drop(tx);
        assert!(next_cmd(&rx, None).is_none());
    }

    #[test]
    fn icon_and_toggle_label_follow_the_state() {
        // O ícone é sempre o do ToolBox; o estado vai por cima.
        for state in [TrayState::Active, TrayState::Paused, TrayState::Blocked] {
            assert_eq!(view(state, None).icon(), "toolbox");
        }
        assert_eq!(view(TrayState::Active, None).overlay(), "");
        assert_eq!(
            view(TrayState::Paused, None).overlay(),
            "media-playback-paused"
        );
        assert_eq!(view(TrayState::Blocked, None).overlay(), "dialog-cancel");
        assert_eq!(Entry::TogglePause.label(TrayState::Active), "Pausar");
        assert_eq!(Entry::TogglePause.label(TrayState::Blocked), "Pausar");
        assert_eq!(Entry::TogglePause.label(TrayState::Paused), "Retomar");
        assert!(
            Entry::Status
                .label(TrayState::Blocked)
                .contains("tela cheia")
        );
    }

    #[test]
    fn pixmap_fallback_is_the_embedded_icon_in_network_argb() {
        let pixmaps = app_pixmaps();
        let sizes: Vec<i32> = pixmaps.iter().map(|p| p.0).collect();
        assert_eq!(sizes, [22, 32, 48, 64, 128]);
        for (w, h, argb) in &pixmaps {
            assert_eq!(w, h);
            assert_eq!(argb.len(), (*w * *h * 4) as usize);
        }
        // O primeiro pixel do 128 px é o canto arredondado do tile (transparente); o centro é
        // a carta, opaca: alfa vem primeiro.
        let rgba = crate::app_icon::rgba(128).expect("128 px");
        let (_, _, argb) = &pixmaps[4];
        let c = (64 * 128 + 64) * 4;
        assert_eq!(argb[c], 255);
        assert_eq!(&argb[c + 1..c + 4], &rgba.pixels[c..c + 3]);
        assert_eq!(argb[0], rgba.pixels[3]);
    }

    #[test]
    fn clicks_map_to_ctl_commands() {
        let c = |e, s| click(e, s);
        assert_eq!(
            c(Entry::TogglePause, TrayState::Active),
            Some(Click::Ctl(CtlCommand::Pause))
        );
        assert_eq!(
            c(Entry::TogglePause, TrayState::Blocked),
            Some(Click::Ctl(CtlCommand::Pause)),
            "bloqueado ainda pode ser pausado à mão"
        );
        assert_eq!(
            c(Entry::TogglePause, TrayState::Paused),
            Some(Click::Ctl(CtlCommand::Resume))
        );
        assert_eq!(
            c(Entry::OpenMenu, TrayState::Active),
            Some(Click::Ctl(CtlCommand::OpenMenu))
        );
        assert_eq!(
            c(Entry::Reload, TrayState::Active),
            Some(Click::Ctl(CtlCommand::ReloadConfig))
        );
        assert_eq!(
            c(Entry::Dictate, TrayState::Paused),
            Some(Click::Ctl(CtlCommand::DictateToggle)),
            "o ditado pela bandeja não depende da pausa dos gestos"
        );
        assert_eq!(Entry::from_id(8), Some(Entry::Dictate));
        assert_eq!(
            c(Entry::ClipHistory, TrayState::Paused),
            Some(Click::Ctl(CtlCommand::ClipHistory)),
            "o histórico pela bandeja não depende da pausa dos gestos"
        );
        assert_eq!(Entry::from_id(9), Some(Entry::ClipHistory));
        assert_eq!(
            c(Entry::EditConfig, TrayState::Active),
            Some(Click::EditConfig)
        );
        assert_eq!(
            c(Entry::Quit, TrayState::Paused),
            Some(Click::Ctl(CtlCommand::Quit))
        );
        assert_eq!(c(Entry::Status, TrayState::Active), None);
        assert_eq!(c(Entry::Separator, TrayState::Active), None);
        assert_eq!(Entry::from_id(0), None);
        assert_eq!(Entry::from_id(99), None);
    }

    #[test]
    fn layout_has_all_entries_with_dbusmenu_types() {
        let (id, root, children) = layout(&view(TrayState::Paused, None));
        assert_eq!(id, 0);
        assert!(root.contains_key("children-display"));
        assert_eq!(children.len(), ENTRIES.len());
        // cada filho é uma variante com a estrutura (ia{sv}av)
        assert_eq!(children[0].value_signature().to_string(), "(ia{sv}av)");
        let p = props(Entry::TogglePause, &view(TrayState::Paused, None));
        assert_eq!(
            p.get("label").and_then(|v| v.downcast_ref::<String>().ok()),
            Some("Retomar".to_owned())
        );
        let sep = props(Entry::Separator, &view(TrayState::Active, None));
        assert_eq!(
            sep.get("type")
                .and_then(|v| v.downcast_ref::<String>().ok()),
            Some("separator".to_owned())
        );
        assert!(!sep.contains_key("label"));
        let st = props(Entry::Status, &view(TrayState::Active, None));
        assert_eq!(
            st.get("enabled")
                .and_then(|v| v.downcast_ref::<bool>().ok()),
            Some(false)
        );
    }

    #[test]
    fn warning_shows_in_tooltip_and_status_line_and_clears() {
        let w = "Configuração inválida; mantida a anterior. TOML parse error at line 2";
        let (icon, _, title, text) = tool_tip(&view(TrayState::Active, Some(w)));
        assert_eq!(icon, WARNING_ICON);
        assert_eq!(title, "ToolBox");
        assert!(text.starts_with("Ativo\n"), "{text}");
        assert!(text.contains(w));
        let (icon, _, _, text) = tool_tip(&view(TrayState::Paused, None));
        assert_eq!(icon, TrayState::Paused.overlay());
        assert_eq!(text, "Pausado");
        let get = |m: &HashMap<String, OwnedValue>, k: &str| {
            m.get(k).and_then(|v| v.downcast_ref::<String>().ok())
        };
        let st = props(Entry::Status, &view(TrayState::Active, Some(w)));
        assert!(get(&st, "label").is_some_and(|l| l.contains(w)));
        assert_eq!(get(&st, "icon-name").as_deref(), Some(WARNING_ICON));
        let st = props(Entry::Status, &view(TrayState::Active, None));
        assert_eq!(get(&st, "label").as_deref(), Some("ToolBox: Ativo"));
        assert!(!st.contains_key("icon-name"));
        // Os outros itens não mudam com o aviso.
        assert_eq!(
            props(Entry::Quit, &view(TrayState::Active, Some(w))),
            props(Entry::Quit, &view(TrayState::Active, None))
        );
    }

    #[test]
    fn busy_swaps_the_icon_and_shows_the_label_until_it_ends() {
        let mut v = View {
            busy: Some("Corrigindo…".into()),
            ..view(TrayState::Active, None)
        };
        assert_eq!(v.icon(), "toolbox");
        assert_eq!(v.overlay(), BUSY_ICON);
        let (icon, _, _, text) = tool_tip(&v);
        assert_eq!(icon, BUSY_ICON);
        assert_eq!(text, "Ativo\nCorrigindo…");
        assert_eq!(status_label(&v), "ToolBox: Ativo — Corrigindo…");
        // Um aviso pede atenção por cima do ícone de trabalho; os dois aparecem na dica.
        v.warning = Some("Configuração inválida".into());
        assert_eq!(tool_tip(&v).0, WARNING_ICON);
        assert_eq!(
            tool_tip(&v).3,
            "Ativo\nCorrigindo… — ⚠ Configuração inválida"
        );
        // Acabou: some a sobreposição; a dica volta ao ícone do ToolBox.
        v.warning = None;
        v.busy = None;
        assert_eq!(v.overlay(), "");
        assert_eq!(tool_tip(&v).0, "toolbox");
        assert_eq!(tool_tip(&v).3, "Ativo");
    }

    #[test]
    fn dictation_notice_is_independent_of_the_config_warning() {
        let info = Notice {
            text: "Reescrevendo via local".into(),
            attention: false,
        };
        let mut v = View {
            notice: Some(info.clone()),
            ..view(TrayState::Active, None)
        };
        // Informativo: sem ícone de atenção.
        assert!(!v.attention());
        let (icon, _, _, text) = tool_tip(&v);
        assert_eq!(icon, "toolbox");
        assert_eq!(text, "Ativo\nReescrevendo via local");
        assert_eq!(status_label(&v), "ToolBox: Ativo — Reescrevendo via local");
        // Aviso: pede atenção.
        v.notice = Some(Notice {
            text: "Provedor indisponível".into(),
            attention: true,
        });
        assert!(v.attention());
        assert_eq!(tool_tip(&v).0, WARNING_ICON);
        // Os dois juntos: a configuração primeiro.
        v.warning = Some("Configuração inválida".into());
        assert_eq!(
            status_label(&v),
            "ToolBox: Ativo — ⚠ Configuração inválida — ⚠ Provedor indisponível"
        );
        v.notice = Some(info);
        assert!(v.attention(), "a configuração ainda pede atenção");
    }
}
