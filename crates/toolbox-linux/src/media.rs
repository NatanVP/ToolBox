//! Controle de mídia via MPRIS2 (`org.mpris.MediaPlayer2.Player`) por D-Bus (`zbus` bloqueante,
//! sem Tokio e sem polling) e volume do sistema (teclado virtual) com queda para o volume do
//! player MPRIS.
//!
//! Logs: só operação, contagem de players e resultado; nunca títulos, artistas nem metadados.

use std::collections::HashMap;
use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use toolbox_core::action::MediaOp;

use crate::keyboard::KeySink;

/// Aviso mostrado na pílula quando não há nenhum player MPRIS aberto.
pub const NO_PLAYER_NOTICE: &str = "Nenhum player tocando";
/// Aviso mostrado quando o navegador não executou o comando mesmo após a tecla de mídia.
pub const BROWSER_REFUSED_NOTICE: &str = "O navegador não deixou pular nesta página";
/// Sugestão quando a extensão Plasma Browser Integration não está presente.
pub const BROWSER_INTEGRATION_NOTICE: &str =
    "Instale a extensão Plasma Browser Integration para controle completo";

/// Prefixo padrão de todos os players MPRIS2 no barramento de sessão.
pub const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
/// Trecho do nome no barramento que identifica a extensão Plasma Browser Integration.
const PLASMA_BROWSER_INTEGRATION: &str = "plasma-browser-integration";
/// Caminho de objeto padrão do MPRIS2.
pub const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
/// Interface do player MPRIS2.
pub const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
/// Passo de volume quando o ajuste vai direto para a propriedade `Volume` do player (5%).
pub const PLAYER_VOLUME_STEP: f64 = 0.05;
/// Prazo máximo por chamada D-Bus ao player, para um player travado não segurar a thread.
const DBUS_TIMEOUT: Duration = Duration::from_secs(2);
/// Tempo máximo esperando confirmação do efeito no player (`PlaybackStatus` ou `mpris:trackid`).
const CONFIRM_TIMEOUT: Duration = Duration::from_millis(300);
/// Intervalo entre leituras durante a janela de confirmação de 300 ms (só enquanto um comando
/// está sendo conferido, nunca em repouso).
const CONFIRM_STEP: Duration = Duration::from_millis(40);

/// Estado de reprodução MPRIS2 (`PlaybackStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

impl PlaybackStatus {
    fn from_mpris(value: &str) -> Self {
        match value {
            "Playing" => PlaybackStatus::Playing,
            "Paused" => PlaybackStatus::Paused,
            _ => PlaybackStatus::Stopped,
        }
    }
}

/// Capacidades anunciadas pelo player MPRIS2 (`CanControl`, `CanPlay`, `CanPause`,
/// `CanGoNext`, `CanGoPrevious`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerCaps {
    pub can_control: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_go_next: bool,
    pub can_go_previous: bool,
}

impl Default for PlayerCaps {
    fn default() -> Self {
        Self {
            can_control: true,
            can_play: true,
            can_pause: true,
            can_go_next: true,
            can_go_previous: true,
        }
    }
}

/// Estado observável do player para confirmar se o comando produziu efeito.
/// Guarda apenas `PlaybackStatus` e o identificador opaco da faixa (`mpris:trackid`),
/// nunca título, artista ou álbum; o `Debug` não expõe o identificador.
#[derive(Clone, PartialEq, Eq)]
pub struct PlayerSnapshot {
    pub status: PlaybackStatus,
    pub track_id: Option<String>,
}

impl std::fmt::Debug for PlayerSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlayerSnapshot")
            .field("status", &self.status)
            .field("has_track_id", &self.track_id.is_some())
            .finish()
    }
}

/// Um player MPRIS2 descoberto no barramento de sessão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerInfo {
    /// Nome no barramento (ex.: `org.mpris.MediaPlayer2.spotify`).
    pub bus_name: String,
    pub status: PlaybackStatus,
    pub caps: PlayerCaps,
}

impl PlayerInfo {
    /// `true` se o player anuncia suporte ao método MPRIS correspondente a `op`.
    pub fn supports(&self, op: MediaOp) -> bool {
        if !self.caps.can_control {
            return false;
        }
        match op {
            MediaOp::PlayPause => match self.status {
                PlaybackStatus::Playing => self.caps.can_pause,
                PlaybackStatus::Paused | PlaybackStatus::Stopped => self.caps.can_play,
            },
            MediaOp::Next => self.caps.can_go_next,
            MediaOp::Previous => self.caps.can_go_previous,
            MediaOp::VolumeUp | MediaOp::VolumeDown => true,
        }
    }
}

/// Resultado de uma operação de mídia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaOutcome {
    /// Comando aplicado com efeito confirmado (no player MPRIS ou no volume do sistema).
    Applied,
    /// Nenhum player MPRIS aberto para atender o comando.
    NoPlayer,
    /// Nem o método MPRIS nem a tecla de mídia produziram efeito confirmado no player.
    NoEffect {
        /// `true` quando não há player `plasma-browser-integration` no barramento.
        suggest_browser_integration: bool,
    },
}

impl MediaOutcome {
    /// Texto de aviso para a pílula (`None` quando o comando foi aplicado com sucesso).
    pub fn notice(self) -> Option<&'static str> {
        match self {
            MediaOutcome::Applied => None,
            MediaOutcome::NoPlayer => Some(NO_PLAYER_NOTICE),
            MediaOutcome::NoEffect {
                suggest_browser_integration: true,
            } => Some(BROWSER_INTEGRATION_NOTICE),
            MediaOutcome::NoEffect {
                suggest_browser_integration: false,
            } => Some(BROWSER_REFUSED_NOTICE),
        }
    }
}

/// Extrai **somente** o identificador opaco da faixa (`mpris:trackid`) de um mapa `Metadata`
/// MPRIS2; nunca lê título, artista nem álbum.
pub fn extract_track_id(metadata: &HashMap<String, zbus::zvariant::OwnedValue>) -> Option<String> {
    let value: &zbus::zvariant::Value<'_> = metadata.get("mpris:trackid")?;
    match value {
        zbus::zvariant::Value::ObjectPath(path) => Some(path.as_str().to_owned()),
        zbus::zvariant::Value::Str(text) => Some(text.as_str().to_owned()),
        _ => None,
    }
}

/// Acesso ao barramento MPRIS2 (o real usa `zbus`; os testes usam um falso ou p2p).
pub trait MediaBus: Send {
    fn list_players(&self) -> io::Result<Vec<PlayerInfo>>;
    fn read_snapshot(&self, bus_name: &str) -> io::Result<PlayerSnapshot>;
    fn call_method(&self, bus_name: &str, method: &str) -> io::Result<()>;
    fn adjust_volume(&self, bus_name: &str, delta: f64) -> io::Result<()>;
}

/// Cliente MPRIS2 real sobre o barramento de sessão via `zbus` bloqueante.
#[derive(Default)]
pub struct ZbusMediaBus {
    conn: Mutex<Option<zbus::blocking::Connection>>,
}

impl std::fmt::Debug for ZbusMediaBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZbusMediaBus").finish_non_exhaustive()
    }
}

impl ZbusMediaBus {
    fn connection(&self) -> io::Result<zbus::blocking::Connection> {
        let mut slot = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(conn) = slot.as_ref() {
            return Ok(conn.clone());
        }
        let conn = zbus::blocking::connection::Builder::session()
            .map_err(dbus_to_io)?
            .method_timeout(DBUS_TIMEOUT)
            .build()
            .map_err(dbus_to_io)?;
        *slot = Some(conn.clone());
        Ok(conn)
    }

    fn reset_connection(&self) {
        let mut slot = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = None;
    }
}

fn dbus_to_io(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("D-Bus MPRIS: {e}"))
}

fn player_proxy<'a>(
    conn: &'a zbus::blocking::Connection,
    bus_name: &'a str,
) -> io::Result<zbus::blocking::Proxy<'a>> {
    zbus::blocking::proxy::Builder::new(conn)
        .destination(bus_name)
        .map_err(dbus_to_io)?
        .path(MPRIS_PATH)
        .map_err(dbus_to_io)?
        .interface(MPRIS_PLAYER_IFACE)
        .map_err(dbus_to_io)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .map_err(dbus_to_io)
}

fn read_playback_status_on(
    conn: &zbus::blocking::Connection,
    bus_name: &str,
) -> io::Result<PlaybackStatus> {
    let proxy = player_proxy(conn, bus_name)?;
    let status: String = proxy.get_property("PlaybackStatus").map_err(dbus_to_io)?;
    Ok(PlaybackStatus::from_mpris(&status))
}

fn read_player_caps_on(conn: &zbus::blocking::Connection, bus_name: &str) -> PlayerCaps {
    let Ok(proxy) = player_proxy(conn, bus_name) else {
        return PlayerCaps::default();
    };
    let flag = |name: &str| proxy.get_property::<bool>(name).unwrap_or(true);
    PlayerCaps {
        can_control: flag("CanControl"),
        can_play: flag("CanPlay"),
        can_pause: flag("CanPause"),
        can_go_next: flag("CanGoNext"),
        can_go_previous: flag("CanGoPrevious"),
    }
}

fn read_snapshot_on(
    conn: &zbus::blocking::Connection,
    bus_name: &str,
) -> io::Result<PlayerSnapshot> {
    let proxy = player_proxy(conn, bus_name)?;
    let status_raw: String = proxy.get_property("PlaybackStatus").map_err(dbus_to_io)?;
    let track_id = proxy
        .get_property::<HashMap<String, zbus::zvariant::OwnedValue>>("Metadata")
        .ok()
        .and_then(|meta| extract_track_id(&meta));
    Ok(PlayerSnapshot {
        status: PlaybackStatus::from_mpris(&status_raw),
        track_id,
    })
}

fn call_mpris_method_on(
    conn: &zbus::blocking::Connection,
    bus_name: &str,
    method: &str,
) -> io::Result<()> {
    let proxy = player_proxy(conn, bus_name)?;
    proxy
        .call_method(method, &())
        .map(|_| ())
        .map_err(dbus_to_io)
}

fn adjust_mpris_volume_on(
    conn: &zbus::blocking::Connection,
    bus_name: &str,
    delta: f64,
) -> io::Result<()> {
    let proxy = player_proxy(conn, bus_name)?;
    let current: f64 = proxy.get_property("Volume").map_err(dbus_to_io)?;
    let next = (current + delta).clamp(0.0, 1.0);
    proxy.set_property("Volume", next).map_err(dbus_to_io)
}

impl MediaBus for ZbusMediaBus {
    fn list_players(&self) -> io::Result<Vec<PlayerInfo>> {
        let conn = self.connection()?;
        let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).map_err(dbus_to_io)?;
        let names = match dbus.list_names() {
            Ok(names) => names,
            Err(e) => {
                self.reset_connection();
                return Err(dbus_to_io(e));
            }
        };
        let mut bus_names: Vec<String> = names
            .into_iter()
            .filter(|n| n.as_str().starts_with(MPRIS_PREFIX))
            .map(|n| n.to_string())
            .collect();
        bus_names.sort();
        let mut players = Vec::with_capacity(bus_names.len());
        for bus_name in bus_names {
            match read_playback_status_on(&conn, &bus_name) {
                Ok(status) => {
                    let caps = read_player_caps_on(&conn, &bus_name);
                    players.push(PlayerInfo {
                        bus_name,
                        status,
                        caps,
                    });
                }
                Err(_) => {
                    tracing::debug!(
                        source = "media",
                        "player MPRIS sem PlaybackStatus; ignorado"
                    );
                }
            }
        }
        Ok(players)
    }

    fn read_snapshot(&self, bus_name: &str) -> io::Result<PlayerSnapshot> {
        let conn = self.connection()?;
        read_snapshot_on(&conn, bus_name)
    }

    fn call_method(&self, bus_name: &str, method: &str) -> io::Result<()> {
        let conn = self.connection()?;
        if let Err(e) = call_mpris_method_on(&conn, bus_name, method) {
            self.reset_connection();
            return Err(e);
        }
        Ok(())
    }

    fn adjust_volume(&self, bus_name: &str, delta: f64) -> io::Result<()> {
        let conn = self.connection()?;
        if let Err(e) = adjust_mpris_volume_on(&conn, bus_name, delta) {
            self.reset_connection();
            return Err(e);
        }
        Ok(())
    }
}

/// Controlador de mídia: guarda em memória o último player ativo para continuar controlando-o
/// mesmo depois de pausado.
pub struct MediaController {
    bus: Box<dyn MediaBus>,
    last_active: Option<String>,
    confirm_timeout: Duration,
    confirm_step: Duration,
}

impl std::fmt::Debug for MediaController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaController")
            .field("has_last_active", &self.last_active.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for MediaController {
    fn default() -> Self {
        Self::new()
    }
}

fn media_key(op: MediaOp) -> &'static str {
    match op {
        MediaOp::PlayPause => "playpause",
        MediaOp::Next => "nextsong",
        MediaOp::Previous => "previoussong",
        MediaOp::VolumeUp => "volumeup",
        MediaOp::VolumeDown => "volumedown",
    }
}

fn effect_confirmed(op: MediaOp, before: &PlayerSnapshot, after: &PlayerSnapshot) -> bool {
    match op {
        MediaOp::PlayPause => after.status != before.status,
        MediaOp::Next | MediaOp::Previous => after.track_id != before.track_id,
        MediaOp::VolumeUp | MediaOp::VolumeDown => true,
    }
}

impl MediaController {
    /// Controlador real sobre o barramento de sessão (conecta sob demanda).
    pub fn new() -> Self {
        Self::with_bus(ZbusMediaBus::default())
    }

    /// Controlador com barramento injetado (testes).
    pub fn with_bus(bus: impl MediaBus + 'static) -> Self {
        Self::with_bus_and_timing(bus, CONFIRM_TIMEOUT, CONFIRM_STEP)
    }

    /// Controlador com barramento e prazos de confirmação injetados (testes).
    pub fn with_bus_and_timing(
        bus: impl MediaBus + 'static,
        confirm_timeout: Duration,
        confirm_step: Duration,
    ) -> Self {
        Self {
            bus: Box::new(bus),
            last_active: None,
            confirm_timeout,
            confirm_step,
        }
    }

    /// Relê o estado do player até `confirm_timeout` para confirmar o efeito do comando.
    fn wait_for_effect(&self, bus_name: &str, op: MediaOp, before: &PlayerSnapshot) -> bool {
        let deadline = Instant::now() + self.confirm_timeout;
        loop {
            if let Ok(after) = self.bus.read_snapshot(bus_name)
                && effect_confirmed(op, before, &after)
            {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let wait = self
                .confirm_step
                .min(deadline.saturating_duration_since(now));
            if wait.is_zero() {
                return false;
            }
            std::thread::sleep(wait);
        }
    }

    /// Executa `op`. Para `PlayPause`/`Next`/`Previous`, escolhe o player tocando ou o último
    /// ativo, respeita `CanControl`/`CanPause`/`CanPlay`/`CanGoNext`/`CanGoPrevious`, confirma
    /// o efeito no player e usa a tecla de mídia como fallback; para volume, tenta o teclado
    /// virtual do sistema e cai no volume do player MPRIS.
    pub fn execute(&mut self, op: MediaOp, keys: &dyn KeySink) -> io::Result<MediaOutcome> {
        match op {
            MediaOp::PlayPause | MediaOp::Next | MediaOp::Previous => {
                let method = match op {
                    MediaOp::PlayPause => "PlayPause",
                    MediaOp::Next => "Next",
                    MediaOp::Previous => "Previous",
                    MediaOp::VolumeUp | MediaOp::VolumeDown => unreachable!(),
                };
                let players = self.bus.list_players()?;
                let Some(target) = pick_player(&players, self.last_active.as_deref())
                    .and_then(|name| players.iter().find(|p| p.bus_name == name))
                    .cloned()
                else {
                    tracing::info!(
                        source = "media",
                        op = op.id(),
                        players = 0usize,
                        resultado = "sem_player",
                        "controle de mídia"
                    );
                    return Ok(MediaOutcome::NoPlayer);
                };
                let before = self
                    .bus
                    .read_snapshot(&target.bus_name)
                    .unwrap_or(PlayerSnapshot {
                        status: target.status,
                        track_id: None,
                    });
                let mut via = "mpris";
                if target.supports(op)
                    && self.bus.call_method(&target.bus_name, method).is_ok()
                    && self.wait_for_effect(&target.bus_name, op, &before)
                {
                    self.last_active = Some(target.bus_name);
                    tracing::info!(
                        source = "media",
                        op = op.id(),
                        players = players.len(),
                        via = "mpris",
                        resultado = "ok",
                        "controle de mídia"
                    );
                    return Ok(MediaOutcome::Applied);
                }
                // Player anunciou que não aceita o método ou o método MPRIS não mudou o estado:
                // tenta a tecla de mídia uma vez pelo teclado virtual.
                if keys.send_combo(media_key(op)).is_ok() {
                    via = "tecla";
                    if self.wait_for_effect(&target.bus_name, op, &before) {
                        self.last_active = Some(target.bus_name);
                        tracing::info!(
                            source = "media",
                            op = op.id(),
                            players = players.len(),
                            via = "tecla",
                            resultado = "ok",
                            "controle de mídia"
                        );
                        return Ok(MediaOutcome::Applied);
                    }
                }
                let has_pbi = players
                    .iter()
                    .any(|p| p.bus_name.contains(PLASMA_BROWSER_INTEGRATION));
                tracing::info!(
                    source = "media",
                    op = op.id(),
                    players = players.len(),
                    via,
                    resultado = "sem_efeito",
                    "controle de mídia"
                );
                Ok(MediaOutcome::NoEffect {
                    suggest_browser_integration: !has_pbi,
                })
            }
            MediaOp::VolumeUp | MediaOp::VolumeDown => {
                let (combo, delta) = match op {
                    MediaOp::VolumeUp => ("volumeup", PLAYER_VOLUME_STEP),
                    MediaOp::VolumeDown => ("volumedown", -PLAYER_VOLUME_STEP),
                    _ => unreachable!(),
                };
                if keys.send_combo(combo).is_ok() {
                    tracing::info!(
                        source = "media",
                        op = op.id(),
                        alvo = "sistema",
                        resultado = "ok",
                        "controle de mídia"
                    );
                    return Ok(MediaOutcome::Applied);
                }
                let players = self.bus.list_players()?;
                let Some(target) =
                    pick_player(&players, self.last_active.as_deref()).map(str::to_owned)
                else {
                    tracing::info!(
                        source = "media",
                        op = op.id(),
                        players = 0usize,
                        resultado = "sem_player",
                        "controle de mídia"
                    );
                    return Ok(MediaOutcome::NoPlayer);
                };
                self.bus.adjust_volume(&target, delta)?;
                self.last_active = Some(target);
                tracing::info!(
                    source = "media",
                    op = op.id(),
                    alvo = "player",
                    players = players.len(),
                    resultado = "ok",
                    "controle de mídia"
                );
                Ok(MediaOutcome::Applied)
            }
        }
    }
}

/// Escolhe o player alvo: primeiro quem está tocando (preferindo `last_active`), depois
/// `last_active` se ainda aberto, depois o primeiro pausado, depois o primeiro parado.
pub fn pick_player<'a>(players: &'a [PlayerInfo], last_active: Option<&str>) -> Option<&'a str> {
    if players.is_empty() {
        return None;
    }
    if let Some(last) = last_active
        && let Some(found) = players
            .iter()
            .find(|p| p.status == PlaybackStatus::Playing && p.bus_name == last)
    {
        return Some(found.bus_name.as_str());
    }
    if let Some(playing) = players.iter().find(|p| p.status == PlaybackStatus::Playing) {
        return Some(playing.bus_name.as_str());
    }
    if let Some(last) = last_active
        && let Some(found) = players.iter().find(|p| p.bus_name == last)
    {
        return Some(found.bus_name.as_str());
    }
    if let Some(paused) = players.iter().find(|p| p.status == PlaybackStatus::Paused) {
        return Some(paused.bus_name.as_str());
    }
    players.first().map(|p| p.bus_name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type KeyHook = Box<dyn Fn(&str) + Send + Sync>;

    #[derive(Default)]
    struct FakeKeys {
        combos: Mutex<Vec<String>>,
        fail: bool,
        hook: Option<KeyHook>,
    }

    impl FakeKeys {
        fn on_combo(hook: impl Fn(&str) + Send + Sync + 'static) -> Self {
            Self {
                combos: Mutex::new(Vec::new()),
                fail: false,
                hook: Some(Box::new(hook)),
            }
        }
    }

    impl KeySink for FakeKeys {
        fn send_combo(&self, combo: &str) -> io::Result<()> {
            if self.fail {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "teclado indisponível",
                ));
            }
            self.combos.lock().expect("lock").push(combo.to_owned());
            if let Some(hook) = &self.hook {
                hook(combo);
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeState {
        players: Vec<PlayerInfo>,
        tracks: HashMap<String, Option<String>>,
        track_seq: u64,
        ignore_mpris: bool,
        calls: Vec<(String, String)>,
        volumes: Vec<(String, f64)>,
    }

    #[derive(Clone, Default)]
    struct FakeBus(Arc<Mutex<FakeState>>);

    impl FakeBus {
        fn set_players(&self, players: Vec<PlayerInfo>) {
            let mut st = self.0.lock().expect("lock");
            for p in &players {
                st.tracks
                    .entry(p.bus_name.clone())
                    .or_insert_with(|| Some(format!("/track/{}/0", p.bus_name)));
            }
            st.players = players;
        }
        fn set_track(&self, bus_name: &str, track_id: Option<&str>) {
            self.0
                .lock()
                .expect("lock")
                .tracks
                .insert(bus_name.to_owned(), track_id.map(str::to_owned));
        }
        fn set_status(&self, bus_name: &str, status: PlaybackStatus) {
            let mut st = self.0.lock().expect("lock");
            if let Some(p) = st.players.iter_mut().find(|p| p.bus_name == bus_name) {
                p.status = status;
            }
        }
        fn ignore_mpris_effects(&self, ignore: bool) {
            self.0.lock().expect("lock").ignore_mpris = ignore;
        }
        fn calls(&self) -> Vec<(String, String)> {
            self.0.lock().expect("lock").calls.clone()
        }
        fn volumes(&self) -> Vec<(String, f64)> {
            self.0.lock().expect("lock").volumes.clone()
        }
    }

    impl MediaBus for FakeBus {
        fn list_players(&self) -> io::Result<Vec<PlayerInfo>> {
            Ok(self.0.lock().expect("lock").players.clone())
        }
        fn read_snapshot(&self, bus_name: &str) -> io::Result<PlayerSnapshot> {
            let st = self.0.lock().expect("lock");
            let status = st
                .players
                .iter()
                .find(|p| p.bus_name == bus_name)
                .map_or(PlaybackStatus::Stopped, |p| p.status);
            let track_id = st.tracks.get(bus_name).cloned().flatten();
            Ok(PlayerSnapshot { status, track_id })
        }
        fn call_method(&self, bus_name: &str, method: &str) -> io::Result<()> {
            let mut st = self.0.lock().expect("lock");
            st.calls.push((bus_name.to_owned(), method.to_owned()));
            if st.ignore_mpris {
                return Ok(());
            }
            match method {
                "PlayPause" => {
                    if let Some(p) = st.players.iter_mut().find(|p| p.bus_name == bus_name) {
                        p.status = if p.status == PlaybackStatus::Playing {
                            PlaybackStatus::Paused
                        } else {
                            PlaybackStatus::Playing
                        };
                    }
                }
                "Next" | "Previous" => {
                    st.track_seq += 1;
                    let seq = st.track_seq;
                    st.tracks
                        .insert(bus_name.to_owned(), Some(format!("/track/{seq}")));
                }
                _ => {}
            }
            Ok(())
        }
        fn adjust_volume(&self, bus_name: &str, delta: f64) -> io::Result<()> {
            self.0
                .lock()
                .expect("lock")
                .volumes
                .push((bus_name.to_owned(), delta));
            Ok(())
        }
    }

    fn player(name: &str, status: PlaybackStatus) -> PlayerInfo {
        PlayerInfo {
            bus_name: format!("{MPRIS_PREFIX}{name}"),
            status,
            caps: PlayerCaps::default(),
        }
    }

    #[test]
    fn media_picks_playing_player_then_last_active() {
        let bus = FakeBus::default();
        let keys = FakeKeys::default();
        let mut ctrl = MediaController::with_bus(bus.clone());

        // 1. Player A pausado e Player B tocando: escolhe B e o memoriza como último ativo.
        bus.set_players(vec![
            player("alpha", PlaybackStatus::Paused),
            player("beta", PlaybackStatus::Playing),
        ]);
        assert_eq!(
            ctrl.execute(MediaOp::PlayPause, &keys).expect("playpause"),
            MediaOutcome::Applied
        );
        assert_eq!(
            bus.calls(),
            vec![("org.mpris.MediaPlayer2.beta".into(), "PlayPause".into())]
        );

        // 2. Agora B pausou (nenhum tocando): continua escolhendo B (último ativo), não A.
        bus.set_players(vec![
            player("alpha", PlaybackStatus::Paused),
            player("beta", PlaybackStatus::Paused),
        ]);
        assert_eq!(
            ctrl.execute(MediaOp::Next, &keys).expect("next"),
            MediaOutcome::Applied
        );
        assert_eq!(
            bus.calls().last(),
            Some(&("org.mpris.MediaPlayer2.beta".into(), "Next".into()))
        );

        // 3. B fechou e só sobrou A pausado: passa a controlar A.
        bus.set_players(vec![player("alpha", PlaybackStatus::Paused)]);
        assert_eq!(
            ctrl.execute(MediaOp::Previous, &keys).expect("previous"),
            MediaOutcome::Applied
        );
        assert_eq!(
            bus.calls().last(),
            Some(&("org.mpris.MediaPlayer2.alpha".into(), "Previous".into()))
        );
    }

    #[test]
    fn media_without_player_notices() {
        let bus = FakeBus::default();
        let keys = FakeKeys::default();
        let mut ctrl = MediaController::with_bus(bus.clone());

        for op in [MediaOp::PlayPause, MediaOp::Next, MediaOp::Previous] {
            assert_eq!(
                ctrl.execute(op, &keys).expect("sem player não é erro"),
                MediaOutcome::NoPlayer
            );
        }
        assert!(bus.calls().is_empty());
        assert_eq!(NO_PLAYER_NOTICE, "Nenhum player tocando");

        // Volume sem teclado virtual e sem player também devolve NoPlayer.
        let broken_keys = FakeKeys {
            fail: true,
            ..Default::default()
        };
        assert_eq!(
            ctrl.execute(MediaOp::VolumeUp, &broken_keys)
                .expect("sem player"),
            MediaOutcome::NoPlayer
        );
    }

    #[test]
    fn media_volume_uses_system_keys_and_falls_back_to_player() {
        let bus = FakeBus::default();
        bus.set_players(vec![player("spotify", PlaybackStatus::Playing)]);
        let keys = FakeKeys::default();
        let mut ctrl = MediaController::with_bus(bus.clone());

        // Com teclado virtual: controla volume do sistema.
        assert_eq!(
            ctrl.execute(MediaOp::VolumeUp, &keys).expect("vol up"),
            MediaOutcome::Applied
        );
        assert_eq!(
            ctrl.execute(MediaOp::VolumeDown, &keys).expect("vol down"),
            MediaOutcome::Applied
        );
        assert_eq!(
            *keys.combos.lock().expect("lock"),
            ["volumeup", "volumedown"]
        );
        assert!(bus.volumes().is_empty());

        // Sem teclado virtual: cai no volume do player MPRIS.
        let broken_keys = FakeKeys {
            fail: true,
            ..Default::default()
        };
        assert_eq!(
            ctrl.execute(MediaOp::VolumeUp, &broken_keys)
                .expect("vol up player"),
            MediaOutcome::Applied
        );
        assert_eq!(
            ctrl.execute(MediaOp::VolumeDown, &broken_keys)
                .expect("vol down player"),
            MediaOutcome::Applied
        );
        assert_eq!(
            bus.volumes(),
            vec![
                ("org.mpris.MediaPlayer2.spotify".into(), PLAYER_VOLUME_STEP),
                ("org.mpris.MediaPlayer2.spotify".into(), -PLAYER_VOLUME_STEP),
            ]
        );
    }

    /// Testa a camada D-Bus (`zbus`) real sobre um par de sockets Unix ponto a ponto contra um
    /// servidor `org.mpris.MediaPlayer2.Player` falso, sem tocar na sessão real do usuário.
    #[test]
    fn media_zbus_p2p_calls_mpris_methods_and_volume() {
        #[derive(Default)]
        struct MprisState {
            status: String,
            volume: f64,
            calls: Vec<String>,
        }

        struct FakeMpris(Arc<Mutex<MprisState>>);

        #[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
        impl FakeMpris {
            #[zbus(property)]
            fn playback_status(&self) -> String {
                self.0.lock().expect("lock").status.clone()
            }

            #[zbus(property)]
            fn can_control(&self) -> bool {
                true
            }

            #[zbus(property)]
            fn can_play(&self) -> bool {
                true
            }

            #[zbus(property)]
            fn can_pause(&self) -> bool {
                true
            }

            #[zbus(property)]
            fn can_go_next(&self) -> bool {
                false
            }

            #[zbus(property)]
            fn can_go_previous(&self) -> bool {
                false
            }

            #[zbus(property)]
            fn metadata(&self) -> HashMap<String, zbus::zvariant::OwnedValue> {
                use zbus::zvariant::{ObjectPath, OwnedValue, Value};
                let mut m = HashMap::new();
                m.insert(
                    "mpris:trackid".into(),
                    OwnedValue::try_from(Value::from(
                        ObjectPath::try_from("/org/mpris/MediaPlayer2/Track/1").expect("path"),
                    ))
                    .expect("trackid"),
                );
                m.insert(
                    "xesam:title".into(),
                    OwnedValue::try_from(Value::from("SEGREDO_P2P")).expect("title"),
                );
                m
            }

            #[zbus(property)]
            fn volume(&self) -> f64 {
                self.0.lock().expect("lock").volume
            }

            #[zbus(property)]
            fn set_volume(&self, value: f64) {
                self.0.lock().expect("lock").volume = value;
            }

            #[zbus(name = "PlayPause")]
            fn play_pause(&self) {
                let mut st = self.0.lock().expect("lock");
                st.calls.push("PlayPause".into());
                st.status = if st.status == "Playing" {
                    "Paused".into()
                } else {
                    "Playing".into()
                };
            }

            #[zbus(name = "Next")]
            fn next(&self) {
                self.0.lock().expect("lock").calls.push("Next".into());
            }

            #[zbus(name = "Previous")]
            fn previous(&self) {
                self.0.lock().expect("lock").calls.push("Previous".into());
            }
        }

        let state = Arc::new(Mutex::new(MprisState {
            status: "Playing".into(),
            volume: 0.98,
            calls: Vec::new(),
        }));
        let (a, b) = std::os::unix::net::UnixStream::pair().expect("par");
        let server_state = Arc::clone(&state);
        let server = std::thread::spawn(move || {
            zbus::blocking::connection::Builder::async_io_unix_stream(a)
                .server(zbus::Guid::generate())
                .expect("guid")
                .p2p()
                .serve_at(MPRIS_PATH, FakeMpris(server_state))
                .expect("serve_at")
                .build()
                .expect("server")
        });
        let client = zbus::blocking::connection::Builder::async_io_unix_stream(b)
            .p2p()
            .build()
            .expect("client");
        let _server = server.join().expect("join");

        let dest = "org.mpris.MediaPlayer2.falso";
        let caps = read_player_caps_on(&client, dest);
        assert!(caps.can_control && caps.can_play && caps.can_pause);
        assert!(!caps.can_go_next && !caps.can_go_previous);
        let snap = read_snapshot_on(&client, dest).expect("snapshot");
        assert_eq!(snap.status, PlaybackStatus::Playing);
        assert_eq!(
            snap.track_id.as_deref(),
            Some("/org/mpris/MediaPlayer2/Track/1")
        );
        assert_eq!(
            read_playback_status_on(&client, dest).expect("status"),
            PlaybackStatus::Playing
        );
        call_mpris_method_on(&client, dest, "PlayPause").expect("playpause");
        assert_eq!(
            read_playback_status_on(&client, dest).expect("status depois"),
            PlaybackStatus::Paused
        );
        call_mpris_method_on(&client, dest, "Next").expect("next");
        call_mpris_method_on(&client, dest, "Previous").expect("previous");
        adjust_mpris_volume_on(&client, dest, PLAYER_VOLUME_STEP).expect("vol up clamp");
        assert!((state.lock().expect("lock").volume - 1.0).abs() < 1e-6);
        adjust_mpris_volume_on(&client, dest, -PLAYER_VOLUME_STEP).expect("vol down");
        assert!((state.lock().expect("lock").volume - 0.95).abs() < 1e-6);
        assert_eq!(
            state.lock().expect("lock").calls,
            ["PlayPause", "Next", "Previous"]
        );
    }

    fn capture_logs(f: impl FnOnce()) -> String {
        use std::sync::Arc;
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl io::Write for Buf {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.lock().expect("lock").extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let make = buf.clone();
        // Com um dispatcher só, o `tracing` decide o interesse de um ponto de log pelo
        // subscriber da thread que passar primeiro por ele; um teste vizinho sem captura o
        // desligaria para esta também. Um segundo dispatcher vivo evita esse atalho.
        static SECOND: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
        SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || make.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, f);
        String::from_utf8(buf.0.lock().expect("lock").clone()).expect("utf8")
    }

    #[test]
    fn capture_logs_survives_a_thread_without_subscriber() {
        fn probe() {
            tracing::info!("sonda_da_captura");
        }
        let logs = capture_logs(|| {
            // Outra thread passa primeiro pelo ponto de log, como um teste vizinho em paralelo.
            std::thread::spawn(probe).join().expect("thread");
            probe();
        });
        assert!(logs.contains("sonda_da_captura"), "{logs:?}");
    }

    #[test]
    fn respects_can_go_next_false_and_uses_media_key() {
        let bus = FakeBus::default();
        let mut p = player("firefox.instance_123", PlaybackStatus::Playing);
        p.caps.can_go_next = false;
        p.caps.can_go_previous = false;
        p.caps.can_pause = false;
        bus.set_players(vec![p]);
        bus.set_track(
            "org.mpris.MediaPlayer2.firefox.instance_123",
            Some("/track/1"),
        );

        // Quando o teclado envia a tecla de mídia, o navegador avança/volta/pausa.
        let bus_for_keys = bus.clone();
        let keys = FakeKeys::on_combo(move |combo| match combo {
            "nextsong" => bus_for_keys.set_track(
                "org.mpris.MediaPlayer2.firefox.instance_123",
                Some("/track/2"),
            ),
            "previoussong" => bus_for_keys.set_track(
                "org.mpris.MediaPlayer2.firefox.instance_123",
                Some("/track/1"),
            ),
            "playpause" => bus_for_keys.set_status(
                "org.mpris.MediaPlayer2.firefox.instance_123",
                PlaybackStatus::Paused,
            ),
            _ => {}
        });

        let mut ctrl = MediaController::with_bus_and_timing(
            bus.clone(),
            Duration::from_millis(20),
            Duration::from_millis(5),
        );
        let logs = capture_logs(|| {
            assert_eq!(
                ctrl.execute(MediaOp::Next, &keys).expect("next"),
                MediaOutcome::Applied
            );
            assert_eq!(
                ctrl.execute(MediaOp::Previous, &keys).expect("previous"),
                MediaOutcome::Applied
            );
            assert_eq!(
                ctrl.execute(MediaOp::PlayPause, &keys).expect("playpause"),
                MediaOutcome::Applied
            );
        });
        assert!(
            bus.calls().is_empty(),
            "não deve chamar método MPRIS quando Can* é falso: {:?}",
            bus.calls()
        );
        assert_eq!(
            *keys.combos.lock().expect("lock"),
            ["nextsong", "previoussong", "playpause"]
        );
        assert!(
            logs.contains("via=\"tecla\"") || logs.contains("via=tecla"),
            "{logs}"
        );
        assert!(
            logs.contains("resultado=\"ok\"") || logs.contains("resultado=ok"),
            "{logs}"
        );
    }

    #[test]
    fn playpause_without_effect_falls_back_to_media_key() {
        let bus = FakeBus::default();
        bus.set_players(vec![player("firefox.instance_42", PlaybackStatus::Playing)]);
        // O MPRIS aceita PlayPause mas não muda o estado.
        bus.ignore_mpris_effects(true);

        let bus_for_keys = bus.clone();
        let keys = FakeKeys::on_combo(move |combo| {
            if combo == "playpause" {
                bus_for_keys.set_status(
                    "org.mpris.MediaPlayer2.firefox.instance_42",
                    PlaybackStatus::Paused,
                );
            }
        });

        let mut ctrl = MediaController::with_bus_and_timing(
            bus.clone(),
            Duration::from_millis(20),
            Duration::from_millis(5),
        );
        let logs = capture_logs(|| {
            assert_eq!(
                ctrl.execute(MediaOp::PlayPause, &keys).expect("playpause"),
                MediaOutcome::Applied
            );
        });
        assert_eq!(
            bus.calls(),
            vec![(
                "org.mpris.MediaPlayer2.firefox.instance_42".into(),
                "PlayPause".into()
            )]
        );
        assert_eq!(*keys.combos.lock().expect("lock"), ["playpause"]);
        assert!(
            logs.contains("via=\"tecla\"") || logs.contains("via=tecla"),
            "{logs}"
        );
        assert!(
            logs.contains("resultado=\"ok\"") || logs.contains("resultado=ok"),
            "{logs}"
        );
    }

    #[test]
    fn result_ok_only_when_effect_confirmed() {
        let bus = FakeBus::default();
        let mut p = player("firefox.instance_77", PlaybackStatus::Playing);
        p.caps.can_go_next = false;
        bus.set_players(vec![p]);
        bus.set_track(
            "org.mpris.MediaPlayer2.firefox.instance_77",
            Some("/track/1"),
        );
        bus.ignore_mpris_effects(true);
        let keys = FakeKeys::default();
        let mut ctrl = MediaController::with_bus_and_timing(
            bus.clone(),
            Duration::from_millis(20),
            Duration::from_millis(5),
        );

        // Sem efeito confirmado: não é Applied e o log não diz resultado="ok".
        let logs_fail = capture_logs(|| {
            let outcome = ctrl.execute(MediaOp::Next, &keys).expect("next sem efeito");
            assert!(
                matches!(outcome, MediaOutcome::NoEffect { .. }),
                "{outcome:?}"
            );
        });
        assert!(
            !logs_fail.contains("resultado=\"ok\"") && !logs_fail.contains("resultado=ok"),
            "não pode logar ok sem confirmar efeito: {logs_fail}"
        );
        assert!(
            logs_fail.contains("sem_efeito"),
            "deve registrar que não houve efeito: {logs_fail}"
        );

        // Agora com efeito confirmado: retorna Applied e loga resultado="ok".
        let bus_for_keys = bus.clone();
        let ok_keys = FakeKeys::on_combo(move |_| {
            bus_for_keys.set_track(
                "org.mpris.MediaPlayer2.firefox.instance_77",
                Some("/track/2"),
            );
        });
        let logs_ok = capture_logs(|| {
            assert_eq!(
                ctrl.execute(MediaOp::Next, &ok_keys).expect("next ok"),
                MediaOutcome::Applied
            );
        });
        assert!(
            logs_ok.contains("resultado=\"ok\"") || logs_ok.contains("resultado=ok"),
            "{logs_ok}"
        );
    }

    #[test]
    fn suggests_browser_integration_when_missing() {
        let keys = FakeKeys::default();

        // Sem player `plasma-browser-integration`: sugere instalar a extensão.
        let bus_no_pbi = FakeBus::default();
        let mut ff = player("firefox.instance_99", PlaybackStatus::Playing);
        ff.caps.can_go_next = false;
        bus_no_pbi.set_players(vec![ff]);
        bus_no_pbi.set_track("org.mpris.MediaPlayer2.firefox.instance_99", Some("/t/1"));
        let mut ctrl1 = MediaController::with_bus_and_timing(
            bus_no_pbi,
            Duration::from_millis(20),
            Duration::from_millis(5),
        );
        let out1 = ctrl1.execute(MediaOp::Next, &keys).expect("sem pbi");
        assert_eq!(
            out1,
            MediaOutcome::NoEffect {
                suggest_browser_integration: true
            }
        );
        assert_eq!(
            out1.notice(),
            Some("Instale a extensão Plasma Browser Integration para controle completo")
        );

        // Com player `plasma-browser-integration` presente: diz que o navegador não deixou pular.
        let bus_with_pbi = FakeBus::default();
        let mut pbi = player("plasma-browser-integration", PlaybackStatus::Playing);
        pbi.caps.can_go_next = false;
        bus_with_pbi.set_players(vec![pbi]);
        bus_with_pbi.set_track(
            "org.mpris.MediaPlayer2.plasma-browser-integration",
            Some("/t/1"),
        );
        let mut ctrl2 = MediaController::with_bus_and_timing(
            bus_with_pbi,
            Duration::from_millis(20),
            Duration::from_millis(5),
        );
        let out2 = ctrl2.execute(MediaOp::Next, &keys).expect("com pbi");
        assert_eq!(
            out2,
            MediaOutcome::NoEffect {
                suggest_browser_integration: false
            }
        );
        assert_eq!(
            out2.notice(),
            Some("O navegador não deixou pular nesta página")
        );
    }

    #[test]
    fn metadata_title_never_logged() {
        use std::collections::HashMap;
        use zbus::zvariant::{ObjectPath, OwnedValue, Value};

        let secret_title = "TITULO_SECRETO_DA_FAIXA_9876";
        let secret_artist = "ARTISTA_SECRETO_4321";
        let track_path = "/org/mpris/MediaPlayer2/Track/42";
        let mut metadata: HashMap<String, OwnedValue> = HashMap::new();
        metadata.insert(
            "xesam:title".into(),
            OwnedValue::try_from(Value::from(secret_title)).expect("title"),
        );
        metadata.insert(
            "xesam:artist".into(),
            OwnedValue::try_from(Value::from(vec![secret_artist])).expect("artist"),
        );
        metadata.insert(
            "mpris:trackid".into(),
            OwnedValue::try_from(Value::from(ObjectPath::try_from(track_path).expect("path")))
                .expect("trackid"),
        );
        assert_eq!(extract_track_id(&metadata).as_deref(), Some(track_path));

        // Mesmo executando Next/Previous com falha ou sucesso, nem título nem artista nem
        // track_id aparecem nos logs.
        let bus = FakeBus::default();
        bus.set_players(vec![player("firefox.instance_1", PlaybackStatus::Playing)]);
        bus.set_track(
            "org.mpris.MediaPlayer2.firefox.instance_1",
            Some(track_path),
        );
        let keys = FakeKeys::default();
        let mut ctrl = MediaController::with_bus_and_timing(
            bus,
            Duration::from_millis(15),
            Duration::from_millis(5),
        );
        let logs = capture_logs(|| {
            let _ = ctrl.execute(MediaOp::Next, &keys);
            let _ = ctrl.execute(MediaOp::Previous, &keys);
        });
        assert!(!logs.contains(secret_title), "título vazou no log: {logs}");
        assert!(
            !logs.contains(secret_artist),
            "artista vazou no log: {logs}"
        );
        assert!(!logs.contains(track_path), "track_id vazou no log: {logs}");
    }
}
