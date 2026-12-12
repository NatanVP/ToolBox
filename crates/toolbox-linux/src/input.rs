//! Captura dos botões laterais: `EVIOCGRAB` no evdev do mouse + clone uinput.
//!
//! Portado do spike 07 (`research/spikes/input-grab`, `docs/research/07-spike-input.md`; decisões
//! D2/D3 em `docs/research/00-decisoes.md`). A regra de curto/longo é a máquina pura
//! [`toolbox_core::gesture`]; aqui ficam só o kernel e as threads.
//!
//! Fluxo: mouse físico (agarrado) → [`Translator`] → clone uinput → compositor. `BTN_SIDE` e
//! `BTN_EXTRA` passam pela máquina de gestos; todo o resto sai no mesmo quadro, sem atraso. A
//! única exceção é a roda vertical enquanto um botão com atalho está em gesto longo: ela vira
//! `DaemonEvent::Wheel` e volta ao app no instante em que o botão é solto.
//!
//! Segurança (AGENTS.md):
//! - o grab só acontece depois de o clone existir e assentar, e com nenhum botão pressionado;
//! - nó com teclas de digitação (ou marcado como teclado pelo udev) é recusado: o clone nunca
//!   repassa nem lê digitação;
//! - o watchdog vigia desde o `EVIOCGRAB` (guarda [`GrabGuard`]), não só o laço principal;
//! - nenhum evento pós-grab é descartado: a fronteira usa os timestamps dos eventos e o
//!   instante do `EVIOCGRAB` (ver [`split_at_grab`]);
//! - [`InputHandle`] solta o grab no `Drop` e em [`InputHandle::shutdown`]; um panic na thread de
//!   captura solta pelo `Drop` dos guardas durante o unwind;
//! - SIGINT/SIGTERM sem tratamento e SIGKILL encerram o processo e o kernel solta o grab ao fechar o
//!   fd (medido no spike 07: imediato, ou 18–52 ms no SIGKILL); um daemon que trata os sinais
//!   chama `shutdown`/`Drop`;
//! - watchdog: se o laço ficar ocupado por mais de 250 ms, outra thread solta o grab; se o
//!   ungrab falhar, o processo encerra (fechar o fd solta o grab) e o systemd o reinicia;
//! - o watchdog nunca escreve log (um stderr parado o prenderia): avisa por canal, e a saída
//!   fatal se identifica pelo código 70;
//! - disparo durante o `EVIOCGRAB` é reconciliado assim que o ioctl volta;
//! - a parada é definitiva: depois dela nenhum grab é registrado;
//! - nenhum `EVIOCGRAB` roda com o mutex do watchdog na mão, e a parada não faz ioctl nem log:
//!   se a soltura não se confirmar em [`RELEASE_LIMIT`], o processo encerra com código 70;
//! - o descritor aberto é revalidado (nome, identidade e capacidades) antes de qualquer grab,
//!   leitura ou clone: o nó pode ter sido reaproveitado depois da escolha pelo sysfs.
//!
//! Desempenho: nenhum timer periódico. O laço dorme em `poll(2)` sem prazo, exceto enquanto um
//! botão lateral está pendente. O watchdog só acorda enquanto o laço está ocupado.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use toolbox_core::config::InputConfig;
use toolbox_core::gesture::{GestureInput, GestureMachine, GestureOutput};
use toolbox_core::{DaemonEvent, SideButton};

use crate::gamepad::{FIXTURE_PREFIX, accepts_input_name, words_from_bytes};
use crate::sys::{
    self, BTN_EXTRA, BTN_LEFT, BTN_SIDE, Caps, DirWatch, EV_ABS, EV_KEY, EV_MSC, EV_REL, EV_SYN,
    Ev, EventFd, KEY_BYTES, KEY_CNT, REL_WHEEL, REL_WHEEL_HI_RES, REL_X, REL_Y, SYN_DROPPED,
    SYN_REPORT, Uinput, test_bit,
};

const SOURCE: &str = "input";
/// Tempo para o compositor abrir o clone antes do grab (spike 07: 300 ms bastam).
const SETTLE: Duration = Duration::from_millis(300);
/// Laço ocupado por mais que isto = travado: o watchdog solta o grab.
const STALL_LIMIT: Duration = Duration::from_millis(250);
/// Depois de um travamento, espera antes de agarrar de novo; desiste após `MAX_STALLS`.
const STALL_BACKOFF: Duration = Duration::from_secs(2);
const MAX_STALLS: u32 = 3;
/// `shutdown`/`Drop` esperam a thread de captura no máximo isto; depois soltam o grab à força e
/// abandonam a thread (um SIGTERM nunca fica preso num `join`).
const STOP_TIMEOUT: Duration = Duration::from_secs(1);
/// Prazo para o watchdog confirmar a soltura na parada forçada; depois dele o processo encerra.
const RELEASE_LIMIT: Duration = Duration::from_secs(1);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Um panic com o lock na mão não deixa estado inválido aqui (só flags e números).
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn integration_error(message: String) -> DaemonEvent {
    DaemonEvent::IntegrationError {
        source: SOURCE,
        message,
    }
}

// =============================================================================== API pública

/// Captura ativa dos botões laterais. Solta o grab no `Drop`.
#[derive(Debug)]
pub struct InputHandle {
    shared: Arc<Shared>,
    capture: Option<JoinHandle<()>>,
    watchdog: Option<JoinHandle<()>>,
}

impl InputHandle {
    /// Inicia a captura numa thread própria. Falha só se `/dev/uinput` não puder ser aberto (sem o
    /// clone não há captura segura); mouse ausente ou sem permissão vira
    /// [`DaemonEvent::IntegrationError`] e a thread espera o mouse aparecer (inotify).
    pub fn spawn(cfg: &InputConfig, tx: Sender<DaemonEvent>) -> io::Result<Self> {
        Self::spawn_with_suspension(cfg, tx, false)
    }

    /// Permite iniciar antes do desbloqueio sem abrir nem agarrar o mouse físico.
    pub fn spawn_with_suspension(
        cfg: &InputConfig,
        tx: Sender<DaemonEvent>,
        suspended: bool,
    ) -> io::Result<Self> {
        uinput_writable()?;
        Self::spawn_with(options(cfg), tx, suspended)
    }

    /// `false` = os botões laterais passam direto, sem gesto (pausa, tela cheia, app excluído).
    pub fn set_enabled(&self, enabled: bool) {
        self.shared.send(Cmd::Enabled(enabled));
    }

    /// Acorda a captura para soltar o grab ao pausar. Na retomada, readquire o mouse sem
    /// perder as configurações de gestos aplicadas durante a pausa.
    pub fn set_suspended(&self, suspended: bool) {
        self.shared.send(Cmd::Suspended(suspended));
    }

    pub fn set_threshold_ms(&self, ms: u32) {
        self.shared.send(Cmd::Threshold(ms));
    }

    /// Liga ou desliga o gesto longo de um botão (papel `Disabled` = `false`): desligado, o botão
    /// passa direto, sem atraso. Um pressionamento já em andamento termina no modo antigo.
    pub fn set_long_press(&self, button: SideButton, enabled: bool) {
        self.shared.send(Cmd::LongPress(button, enabled));
    }

    /// O botão segura um atalho: durante o gesto longo dele a roda não chega ao app e vira
    /// `DaemonEvent::Wheel`.
    pub fn set_wheel_hold(&self, button: SideButton, on: bool) {
        self.shared.send(Cmd::WheelHold(button, on));
    }

    /// Liga ou desliga a retenção do clique curto dos laterais (ditado em modo alternância
    /// gravando): o clique retido não sai no clone e chega como `DaemonEvent::CapturedClick`.
    /// Desliga sozinha depois de `toolbox_core::gesture::CLICK_CAPTURE_MAX_US`.
    pub fn set_click_capture(&self, on: bool) {
        self.shared.send(Cmd::ClickCapture(on));
    }

    /// Reenvia no clone o clique (press+release) de um botão retido que o daemon não usou.
    /// Sem mouse agarrado agora, não faz nada.
    pub fn replay_click(&self, button: SideButton) {
        self.shared.send(Cmd::ReplayClick(button));
    }

    /// Para a captura, solta o grab e espera as threads terminarem.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn spawn_with(opts: Options, tx: Sender<DaemonEvent>, suspended: bool) -> io::Result<Self> {
        let shared = Arc::new(Shared::new()?);
        let watchdog = {
            let (shared, tx) = (shared.clone(), tx.clone());
            std::thread::Builder::new()
                .name("toolbox-input-watchdog".into())
                .spawn(move || shared.wd.run(&tx))?
        };
        let capture = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("toolbox-input".into())
                .spawn(move || capture_thread(&opts, &shared, &tx, suspended))?
        };
        Ok(InputHandle {
            shared,
            capture: Some(capture),
            watchdog: Some(watchdog),
        })
    }

    fn stop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.shared.send(Cmd::Stop);
        if let Some(t) = self.capture.take() {
            if self.shared.wait_done(STOP_TIMEOUT) {
                let _ = t.join();
            } else {
                // Thread travada (ex.: syscall presa): o grab sai agora e a thread é abandonada;
                // o processo pode terminar sem esperá-la.
                let released = self.shared.wd.force_release(RELEASE_LIMIT);
                report_forced_stop(released);
                drop(t);
            }
        }
        // Daqui em diante não há grab registrado nem ioctl de soltura em andamento.
        self.shared.wd.stop();
        if let Some(t) = self.watchdog.take() {
            let _ = t.join();
        }
    }
}

/// Registra a parada forçada em outra thread: a captura pode estar presa com o lock do stderr, e
/// a parada não pode esperar por ele. Se o processo sair antes, a linha se perde.
fn report_forced_stop(released: bool) {
    let _ = std::thread::Builder::new()
        .name("toolbox-input-log".into())
        .spawn(move || {
            tracing::error!(
                released,
                "captura não terminou em {} ms; {}",
                STOP_TIMEOUT.as_millis(),
                forced_stop_message(released)
            );
        });
}

fn forced_stop_message(released: bool) -> &'static str {
    if released {
        "grab solto à força"
    } else {
        "nenhum grab confirmado para soltar; novos grabs recusados"
    }
}

impl Drop for InputHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

// ============================================================================ estado comum

#[derive(Debug)]
enum Cmd {
    Suspended(bool),
    Enabled(bool),
    Threshold(u32),
    LongPress(SideButton, bool),
    ClickCapture(bool),
    WheelHold(SideButton, bool),
    ReplayClick(SideButton),
    Stop,
    /// Só testes: trava o laço para acionar o watchdog.
    #[cfg(test)]
    Stall(Duration),
    /// Só testes: panic dentro do laço de captura.
    #[cfg(test)]
    Panic,
}

#[derive(Debug)]
struct Shared {
    wake: EventFd,
    cmds: Mutex<Vec<Cmd>>,
    stopping: AtomicBool,
    wd: Watchdog,
    /// Nó do clone atual: o inotify do próprio clone não conta como hotplug.
    clone_node: Mutex<Option<PathBuf>>,
    /// A thread de captura terminou (inclusive por panic).
    done: Mutex<bool>,
    done_cv: Condvar,
    #[cfg(test)]
    acquires: std::sync::atomic::AtomicU32,
}

impl Shared {
    fn new() -> io::Result<Self> {
        Ok(Shared {
            wake: EventFd::new()?,
            cmds: Mutex::new(Vec::new()),
            stopping: AtomicBool::new(false),
            wd: Watchdog::default(),
            clone_node: Mutex::new(None),
            done: Mutex::new(false),
            done_cv: Condvar::new(),
            #[cfg(test)]
            acquires: std::sync::atomic::AtomicU32::new(0),
        })
    }

    fn send(&self, c: Cmd) {
        lock(&self.cmds).push(c);
        self.wake.wake();
    }

    fn take_cmds(&self) -> Vec<Cmd> {
        self.wake.drain();
        std::mem::take(&mut *lock(&self.cmds))
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    fn mark_done(&self) {
        *lock(&self.done) = true;
        self.done_cv.notify_all();
    }

    /// Espera a thread de captura terminar, no máximo `limit`.
    fn wait_done(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let mut done = lock(&self.done);
        while !*done {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            done = self
                .done_cv
                .wait_timeout(done, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Dorme até `d` passar ou alguém pedir parada; devolve `true` se for para parar.
    fn sleep_or_stop(&self, d: Duration) -> bool {
        let deadline = Instant::now() + d;
        while !self.stopping() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let mut p = [pollin(self.wake.fd())];
            // Erro de poll aqui só encurta a espera.
            if sys::poll(&mut p, Some(left)).is_err() {
                return self.stopping();
            }
            // Comandos que não são de parada ficam na fila para o laço.
            if p[0].revents != 0 && !self.stopping() {
                std::thread::sleep(left.min(Duration::from_millis(20)));
            }
        }
        true
    }
}

fn pollin(fd: RawFd) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

fn options(cfg: &InputConfig) -> Options {
    Options {
        device: cfg.device.as_ref().map(PathBuf::from),
        threshold_ms: cfg.long_press_ms,
        settle: SETTLE,
        allow_virtual: false,
        name_match: None,
        #[cfg(test)]
        stall_after_grab: Duration::ZERO,
    }
}

/// Abre `/dev/uinput` para escrita e fecha em seguida, sem criar dispositivo.
pub fn uinput_writable() -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/uinput")
        .map(drop)
        .map_err(|e| io::Error::new(e.kind(), format!("/dev/uinput: {e}")))
}

/// Mouse que a captura escolheria, visto pelo diagnóstico (`toolboxd doctor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseProbe {
    pub node: PathBuf,
    /// Nome do dispositivo no kernel (não é dado do usuário).
    pub name: String,
    pub side: bool,
    pub extra: bool,
}

/// Escolhe o mouse pela mesma regra da captura e o abre **só para leitura, sem grab**: confirma
/// o acesso e os botões laterais por `EVIOCGBIT`. Nenhum evento é lido.
pub fn probe_mouse(cfg: &InputConfig) -> io::Result<MouseProbe> {
    let opts = options(cfg);
    let node = resolve(&opts)?;
    let (file, name) = open_mouse(&node, &opts)?;
    let mut key = [0u8; KEY_BYTES];
    sys::bits(file.as_raw_fd(), EV_KEY, &mut key)?;
    Ok(MouseProbe {
        node,
        name,
        side: test_bit(&key, usize::from(BTN_SIDE)),
        extra: test_bit(&key, usize::from(BTN_EXTRA)),
    })
}

// ================================================================================ watchdog

#[derive(Debug)]
struct Watchdog {
    st: Mutex<WdState>,
    cv: Condvar,
    /// Avisa que um ungrab feito fora da thread dona do fd terminou.
    released_cv: Condvar,
    /// `EVIOCGRAB(1)`; trocado nos testes para atrasar a aquisição.
    engage: fn(RawFd) -> io::Result<()>,
    /// `errno` de um ungrab que falhou antes de fechar o fd: registrado só depois de fechado.
    close_error: AtomicI32,
    /// `EVIOCGRAB(0)`; trocado nos testes para simular erros.
    ungrab: fn(RawFd) -> io::Result<()>,
    /// Último recurso quando o ungrab falha: não volta (nos testes, só registra).
    terminate: fn(),
}

impl Default for Watchdog {
    fn default() -> Self {
        Watchdog::with_io(|fd| sys::grab(fd, false), exit_to_release_grab)
    }
}

/// Encerra o processo: o kernel fecha os descritores e, com o último, solta o grab. `_exit` não
/// roda destrutores nem `atexit`, que poderiam travar na thread presa. A saída com erro faz o
/// systemd reiniciar o daemon (`Restart=on-failure`).
fn exit_to_release_grab() {
    // SAFETY: `_exit` não tem pré-condições e não devolve o controle.
    unsafe { libc::_exit(70) } // EX_SOFTWARE
}

#[derive(Debug)]
struct WdState {
    /// Momento em que o laço saiu do `poll`; `None` = dormindo no `poll`.
    busy_since: Option<Instant>,
    /// O watchdog está acordado vigiando (o laço não precisa notificá-lo).
    armed: bool,
    /// fd agarrado, ou a agarrar (-1 = nenhum).
    grab_fd: RawFd,
    /// O `EVIOCGRAB(1)` ainda não voltou: "não há grab" não vale como resposta definitiva.
    pending: bool,
    /// O watchdog está num ungrab do fd (sem o lock): ele não pode ser fechado ainda.
    releasing: bool,
    fired: bool,
    /// Parada definitiva: não volta a `false` e recusa novos registros.
    stop: bool,
}

impl Default for WdState {
    fn default() -> Self {
        WdState {
            busy_since: None,
            armed: false,
            grab_fd: -1,
            pending: false,
            releasing: false,
            fired: false,
            stop: false,
        }
    }
}

impl Watchdog {
    fn with_io(ungrab: fn(RawFd) -> io::Result<()>, terminate: fn()) -> Self {
        Watchdog {
            st: Mutex::default(),
            cv: Condvar::new(),
            released_cv: Condvar::new(),
            engage: |fd| sys::grab(fd, true),
            close_error: AtomicI32::new(0),
            ungrab,
            terminate,
        }
    }

    /// Solta o grab de `fd`, repetindo em `EINTR`. `true` = havia grab e saiu; `false` = não há
    /// grab nosso (`ENODEV`: dispositivo removido; `EINVAL`: este descritor não o tem).
    fn try_ungrab(&self, fd: RawFd) -> io::Result<bool> {
        loop {
            match (self.ungrab)(fd) {
                Ok(()) => return Ok(true),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENODEV | libc::EINVAL)) => {
                    return Ok(false);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Solta o grab por fora da thread de captura, que está travada e não vai fechar o fd. O
    /// ioctl roda **sem o lock** (o kernel pode retê-lo); `releasing` segura o fd aberto.
    /// `Ok(true)` = o grab saiu; `Ok(false)` = o `EVIOCGRAB` ainda não voltou e não há o que
    /// soltar por ora (o fd continua registrado).
    fn release_stalled<'a>(
        &'a self,
        mut s: MutexGuard<'a, WdState>,
    ) -> (MutexGuard<'a, WdState>, io::Result<bool>) {
        s.fired = true;
        s.releasing = true;
        let (fd, pending) = (s.grab_fd, s.pending);
        drop(s);
        let result = self.try_ungrab(fd);
        let mut s = lock(&self.st);
        s.releasing = false;
        let result = result.map(|had| had || !pending);
        if matches!(result, Ok(true)) {
            s.grab_fd = -1;
        }
        self.released_cv.notify_all();
        (s, result)
    }

    /// Chamado assim que o `EVIOCGRAB(1)` volta com sucesso. `false` = o watchdog disparou no
    /// meio da aquisição: o grab é solto aqui mesmo e a sessão está perdida.
    fn confirm(&self, fd: RawFd) -> bool {
        let mut s = lock(&self.st);
        s.pending = false;
        if !s.fired && !s.stop {
            s.busy_since = Some(Instant::now());
            return true;
        }
        s.fired = true;
        drop(s);
        // O fd continua registrado durante o ioctl: a parada só o dá por solto depois.
        if self.try_ungrab(fd).is_err() {
            (self.terminate)();
        }
        self.clear_grab();
        false
    }

    /// O laço acordou. Devolve `false` se o watchdog já soltou o grab (sessão perdida).
    fn busy(&self) -> bool {
        let mut s = lock(&self.st);
        s.busy_since = Some(Instant::now());
        if !s.armed {
            s.armed = true;
            self.cv.notify_one();
        }
        !s.fired
    }

    /// `true` se o watchdog já soltou o grab desta sessão.
    fn lost(&self) -> bool {
        lock(&self.st).fired
    }

    /// O laço vai dormir no `poll`.
    fn idle(&self) {
        lock(&self.st).busy_since = None;
    }

    /// Registra o fd que vai ser agarrado e já começa a contar como "ocupado": um travamento
    /// entre o `EVIOCGRAB` e o primeiro `poll` também solta o grab. `false` = a captura já foi
    /// parada e o grab não pode ser feito.
    fn set_grab(&self, fd: RawFd) -> bool {
        let mut s = lock(&self.st);
        if s.stop {
            return false;
        }
        s.grab_fd = fd;
        s.pending = true;
        s.fired = false;
        s.busy_since = Some(Instant::now());
        if !s.armed {
            s.armed = true;
            self.cv.notify_one();
        }
        true
    }

    /// Parada com a thread de captura travada: marca a parada definitiva, pede a soltura ao
    /// watchdog e espera a confirmação no máximo `limit`. Não faz ioctl nem log, e nunca
    /// bloqueia no mutex: estourado o prazo, encerra o processo. `true` se havia grab e saiu.
    fn force_release(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let mut had_grab = None;
        loop {
            let state = match self.st.try_lock() {
                Ok(s) => Some(s),
                Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            if let Some(mut s) = state {
                let had = *had_grab.get_or_insert_with(|| {
                    s.stop = true;
                    self.cv.notify_one();
                    s.grab_fd >= 0
                });
                if s.grab_fd < 0 && !s.releasing {
                    return had;
                }
            }
            if Instant::now() >= deadline {
                (self.terminate)(); // não volta (só nos testes)
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Antes de fechar o fd: espera um ungrab do watchdog em andamento, e ele não mexe mais nele.
    fn clear_grab(&self) {
        let mut s = lock(&self.st);
        while s.releasing {
            s = self
                .released_cv
                .wait(s)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        s.grab_fd = -1;
        s.busy_since = None;
    }

    /// Pede o fim da thread do watchdog.
    fn stop(&self) {
        lock(&self.st).stop = true;
        self.cv.notify_one();
    }

    fn run(&self, tx: &Sender<DaemonEvent>) {
        let mut s = lock(&self.st);
        loop {
            // Parado, só termina sem grab registrado (nem aquisição pendente).
            if s.stop && s.grab_fd < 0 {
                return;
            }
            if !s.armed && !s.stop {
                s = self
                    .cv
                    .wait(s)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                continue;
            }
            let stalled = s.busy_since.map(|t| t.elapsed());
            // Na parada o grab sai já; fora dela, só com o laço travado.
            let due = s.stop || stalled.is_some_and(|el| el >= STALL_LIMIT);
            if !due {
                match stalled {
                    None => s.armed = false, // laço dormindo: nada a vigiar até o próximo `busy`
                    Some(el) => {
                        s = self
                            .cv
                            .wait_timeout(s, STALL_LIMIT - el)
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .0;
                    }
                }
                continue;
            }
            if s.grab_fd < 0 {
                s.armed = false;
                continue;
            }
            // Nenhum log aqui: se o stderr parar, o watchdog tem de continuar.
            let (guard, result) = self.release_stalled(s);
            s = guard;
            match result {
                Ok(true) => {
                    s.armed = false;
                    let _ = tx.send(integration_error(match stalled {
                        Some(el) if !s.stop => format!(
                            "laço de captura travado por {} ms; grab do mouse solto pelo watchdog",
                            el.as_millis()
                        ),
                        _ => "grab do mouse solto na parada".to_owned(),
                    }));
                }
                // ioctl ainda não voltou: confere de novo depois de um prazo
                Ok(false) => {
                    s.busy_since = Some(Instant::now());
                    if s.stop {
                        s = self
                            .cv
                            .wait_timeout(s, Duration::from_millis(20))
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .0;
                    }
                }
                Err(_) => {
                    drop(s);
                    (self.terminate)(); // não volta (só nos testes)
                    return;
                }
            }
        }
    }
}

// ========================================================================= dispositivos

#[derive(Debug, Clone)]
struct Options {
    /// Caminho configurado (`/dev/input/by-id/...` ou `eventN`); `None` = detectar.
    device: Option<PathBuf>,
    threshold_ms: u32,
    settle: Duration,
    /// Só testes: aceita uma fonte virtual (o mouse falso).
    allow_virtual: bool,
    /// Só testes: aceita apenas dispositivos com este nome exato.
    name_match: Option<String>,
    /// Só testes: trava `acquire` logo depois do `EVIOCGRAB` (watchdog e fronteira do grab).
    #[cfg(test)]
    stall_after_grab: Duration,
}

/// Bitmap do sysfs (`capabilities/*`): palavras hexadecimais de 64 bits, a mais significativa
/// primeiro.
fn parse_caps(s: &str) -> Vec<u64> {
    let mut words: Vec<u64> = s
        .split_whitespace()
        .map(|w| u64::from_str_radix(w, 16).unwrap_or(0))
        .collect();
    words.reverse();
    words
}

fn has(words: &[u64], bit: u16) -> bool {
    let (w, b) = (usize::from(bit) / 64, u32::from(bit) % 64);
    words.get(w).is_some_and(|x| x & (1u64 << b) != 0)
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Ok,
    ReservedName,
    Virtual,
    NoRelXY,
    /// Anuncia teclas de digitação: capturar leria o que o usuário digita.
    TypingKeys,
    /// O udev marcou o nó como teclado (`ID_INPUT_KEYBOARD=1`).
    UdevKeyboard,
    NoLeft,
    NoSideButtons,
    HasAbs,
}

/// Teclas cuja presença indica teclado (letras, dígitos, Enter, espaço, Backspace, Tab). Um mouse
/// "híbrido" que expõe isso no mesmo nó é recusado: o grab leria a digitação.
fn typing_keys() -> impl Iterator<Item = u16> {
    (2..=11) // 1..0
        .chain(14..=25) // Backspace, Tab, Q..P
        .chain(28..=28) // Enter
        .chain(30..=38) // A..L
        .chain(44..=50) // Z..M
        .chain(57..=57) // espaço
}

/// Regra de elegibilidade (adaptada do CursorPie, MIT, ver `sys.rs`): só dispositivos físicos
/// (nunca sob `/devices/virtual/`, onde aparecem o próprio clone e o ydotool), com REL_X, REL_Y,
/// BTN_LEFT, BTN_SIDE ou BTN_EXTRA, sem eixos absolutos e sem nada de teclado.
fn judge(
    name: &str,
    only: Option<&str>,
    is_virtual: bool,
    key: &str,
    rel: &str,
    abs: &str,
    udev_keyboard: bool,
) -> Verdict {
    judge_words(
        name,
        only,
        is_virtual,
        &parse_caps(key),
        &parse_caps(rel),
        &parse_caps(abs),
        udev_keyboard,
    )
}

/// [`judge`] sobre os bitmaps do `EVIOCGBIT`, lidos pelo próprio descritor aberto.
fn judge_bits(
    name: &str,
    only: Option<&str>,
    is_virtual: bool,
    key: &[u8],
    rel: &[u8],
    abs: &[u8],
    udev_keyboard: bool,
) -> Verdict {
    judge_words(
        name,
        only,
        is_virtual,
        &words_from_bytes(key),
        &words_from_bytes(rel),
        &words_from_bytes(abs),
        udev_keyboard,
    )
}

fn judge_words(
    name: &str,
    only: Option<&str>,
    is_virtual: bool,
    key: &[u64],
    rel: &[u64],
    abs: &[u64],
    udev_keyboard: bool,
) -> Verdict {
    if !accepts_input_name(only, name) {
        return Verdict::ReservedName;
    }
    if is_virtual {
        Verdict::Virtual
    } else if !(has(rel, REL_X) && has(rel, REL_Y)) {
        Verdict::NoRelXY
    } else if typing_keys().any(|k| has(key, k)) {
        Verdict::TypingKeys
    } else if udev_keyboard {
        Verdict::UdevKeyboard
    } else if !has(key, BTN_LEFT) {
        Verdict::NoLeft
    } else if !(has(key, BTN_SIDE) || has(key, BTN_EXTRA)) {
        Verdict::NoSideButtons
    } else if abs.iter().any(|&w| w != 0) {
        Verdict::HasAbs
    } else {
        Verdict::Ok
    }
}

fn sysfs_dir(node: &Path) -> Option<PathBuf> {
    Some(Path::new("/sys/class/input").join(node.file_name()?))
}

/// `true` se o nó `/dev/input/eventN` pertence a um dispositivo virtual (ou não dá para saber).
fn is_virtual(node: &Path) -> bool {
    sysfs_dir(node).is_none_or(|d| sysfs_is_virtual(&d))
}

fn sysfs_is_virtual(dir: &Path) -> bool {
    std::fs::canonicalize(dir)
        .ok()
        .is_none_or(|p| p.to_string_lossy().contains("/devices/virtual/"))
}

/// `ID_INPUT_KEYBOARD=1` no banco do udev (`/run/udev/data/c<maj>:<min>`); só leitura.
fn udev_says_keyboard(dir: &Path) -> bool {
    let Ok(dev) = std::fs::read_to_string(dir.join("dev")) else {
        return false;
    };
    std::fs::read_to_string(format!("/run/udev/data/c{}", dev.trim()))
        .is_ok_and(|db| db.lines().any(|l| l == "E:ID_INPUT_KEYBOARD=1"))
}

fn verdict_of(node: &Path, opts: &Options) -> (Verdict, String) {
    let Some(dir) = sysfs_dir(node) else {
        return (Verdict::Virtual, String::new());
    };
    let read = |f: &str| std::fs::read_to_string(dir.join("device").join(f)).unwrap_or_default();
    let name = read("name").trim().to_owned();
    let v = judge(
        &name,
        opts.name_match.as_deref(),
        !opts.allow_virtual && is_virtual(node),
        &read("capabilities/key"),
        &read("capabilities/rel"),
        &read("capabilities/abs"),
        udev_says_keyboard(&dir),
    );
    if matches!(v, Verdict::TypingKeys | Verdict::UdevKeyboard) {
        // Só chega aqui um nó com REL_X/REL_Y: parece mouse, mas tem teclado.
        tracing::info!(node = %node.display(), device = %name, verdict = ?v,
            "nó híbrido mouse+teclado recusado: capturá-lo leria a digitação");
    }
    (v, name)
}

/// Escolhe o nó a agarrar.
fn resolve(opts: &Options) -> io::Result<PathBuf> {
    if let Some(p) = &opts.device {
        let node = std::fs::canonicalize(p)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display())))?;
        let (v, name) = verdict_of(&node, opts);
        if v != Verdict::Ok {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} (\"{name}\") recusado: {v:?}", node.display()),
            ));
        }
        return Ok(node);
    }
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/input")?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("event"))
        .collect();
    names.sort_by_key(|n| n[5..].parse::<u32>().unwrap_or(u32::MAX));
    for ev in names {
        let node = PathBuf::from("/dev/input").join(&ev);
        let (v, _) = verdict_of(&node, opts);
        if v == Verdict::Ok {
            return Ok(node);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "nenhum mouse com botões laterais encontrado",
    ))
}

/// Abre o nó escolhido e o revalida **pelo descritor**, antes de qualquer grab, leitura de evento
/// ou clone: o nó pode ter sido reaproveitado (por um teclado) depois da consulta ao sysfs.
fn open_mouse(node: &Path, opts: &Options) -> io::Result<(File, String)> {
    let file = sys::open_evdev(node, false)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", node.display())))?;
    let fd = file.as_raw_fd();
    let name = sys::name(fd)?;
    let mut key = [0u8; KEY_BYTES];
    sys::bits(fd, EV_KEY, &mut key)?;
    let mut rel = [0u8; 2];
    sys::bits(fd, EV_REL, &mut rel)?;
    let mut abs = [0u8; 8];
    sys::bits(fd, EV_ABS, &mut abs)?;
    // Identidade no udev/sysfs pelo número do dispositivo aberto, não pelo caminho.
    let rdev = file.metadata()?.rdev();
    let dir = PathBuf::from(format!(
        "/sys/dev/char/{}:{}",
        libc::major(rdev),
        libc::minor(rdev)
    ));
    let verdict = judge_bits(
        &name,
        opts.name_match.as_deref(),
        !opts.allow_virtual && sysfs_is_virtual(&dir),
        &key,
        &rel,
        &abs,
        udev_says_keyboard(&dir),
    );
    if verdict != Verdict::Ok {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("dispositivo aberto recusado: {verdict:?}"),
        ));
    }
    Ok((file, name))
}

// ============================================================================== tradutor

/// Teto de dentes da roda por evento (um valor absurdo não vira uma rajada de teclas).
const MAX_WHEEL_STEPS: i32 = 10;

fn side(code: u16) -> Option<SideButton> {
    match code {
        BTN_SIDE => Some(SideButton::Back),
        BTN_EXTRA => Some(SideButton::Forward),
        _ => None,
    }
}

fn code_of(b: SideButton) -> u16 {
    match b {
        SideButton::Back => BTN_SIDE,
        SideButton::Forward => BTN_EXTRA,
    }
}

fn set_bit(bits: &mut [u8; KEY_BYTES], code: u16, on: bool) {
    let (i, m) = (usize::from(code / 8), 1u8 << (code % 8));
    if let Some(b) = bits.get_mut(i) {
        if on {
            *b |= m;
        } else {
            *b &= !m;
        }
    }
}

/// Do fluxo do mouse físico para o do clone, puro (sem E/S).
///
/// Trabalha por quadro (eventos até `SYN_REPORT`): eventos dos laterais vão para a máquina de
/// gestos e são engolidos; o resto sai no mesmo quadro. Um quadro que fica só com `MSC_SCAN` não é
/// emitido. As saídas da máquina (clique curto, repasse) viram quadros próprios logo depois.
/// `SYN_DROPPED`: descarta até o próximo `SYN_REPORT` e pede resync (`EVIOCGKEY`).
#[derive(Debug)]
struct Translator {
    suspended: bool,
    gm: GestureMachine,
    frame: Vec<Ev>,
    dropping: bool,
    /// Botões/teclas cujo press saiu no clone e ainda não foi solto.
    down: [u8; KEY_BYTES],
    /// Cliques retidos que o daemon devolveu (`Cmd::ReplayClick`), a sair no clone.
    replays: Vec<SideButton>,
}

impl Translator {
    fn new(threshold_ms: u32) -> Self {
        Translator {
            suspended: false,
            gm: GestureMachine::new(threshold_ms),
            frame: Vec::with_capacity(16),
            dropping: false,
            down: [0; KEY_BYTES],
            replays: Vec::new(),
        }
    }

    /// Clone novo: nada pressionado nele, nenhum quadro pela metade, nenhum reenvio velho.
    fn new_session(&mut self) {
        self.down = [0; KEY_BYTES];
        self.replays.clear();
        self.frame.clear();
        self.dropping = false;
    }

    /// Um evento lido do mouse físico. Devolve `true` quando o chamador deve fazer resync agora.
    fn feed(&mut self, ev: Ev, out: &mut Vec<Ev>, notes: &mut Vec<GestureOutput>) -> bool {
        if ev.kind == EV_SYN && ev.code == SYN_DROPPED {
            self.frame.clear();
            self.dropping = true;
            return false;
        }
        if ev.kind == EV_SYN && ev.code == SYN_REPORT {
            if self.dropping {
                self.dropping = false;
                self.frame.clear();
                return true;
            }
            self.flush(ev, out, notes);
            return false;
        }
        if !self.dropping {
            self.frame.push(ev);
        }
        false
    }

    fn flush(&mut self, syn: Ev, out: &mut Vec<Ev>, notes: &mut Vec<GestureOutput>) {
        let first = notes.len();
        let start = out.len();
        let mut useful = false;
        let frame = std::mem::take(&mut self.frame);
        for ev in &frame {
            if ev.kind == EV_KEY {
                if let Some(b) = side(ev.code) {
                    let input = match ev.value {
                        1 => GestureInput::Press(b, ev.time_us()),
                        0 => GestureInput::Release(b, ev.time_us()),
                        _ => continue, // autorepeat: engolido
                    };
                    self.gm.step(input, notes);
                    continue;
                }
                set_bit(&mut self.down, ev.code, ev.value != 0);
            }
            // Atalho segurado: a roda não chega ao app; cada dente vira um aviso.
            if ev.kind == EV_REL
                && matches!(ev.code, REL_WHEEL | REL_WHEEL_HI_RES)
                && let Some(button) = self.gm.wheel_owner()
            {
                if ev.code == REL_WHEEL && ev.value != 0 {
                    notes.push(GestureOutput::Wheel {
                        button,
                        steps: ev.value.clamp(-MAX_WHEEL_STEPS, MAX_WHEEL_STEPS),
                    });
                }
                continue;
            }
            useful |= ev.kind != EV_MSC;
            out.push(*ev);
        }
        self.frame = frame;
        self.frame.clear();
        if useful {
            out.push(syn);
        } else {
            out.truncate(start); // só MSC_SCAN (do botão engolido): não emite
        }
        self.apply(first, notes, syn.time_us(), out);
    }

    /// Cliques devolvidos pelo daemon: press+release do botão original no clone, agora.
    fn flush_replays(&mut self, now: u64, out: &mut Vec<Ev>) {
        for b in std::mem::take(&mut self.replays) {
            let c = code_of(b);
            if test_bit(&self.down, usize::from(c)) {
                continue; // o botão está repassado e pressionado: um clique agora o soltaria
            }
            for v in [1, 0] {
                out.push(Ev::new(EV_KEY, c, v).at(now));
                out.push(Ev::syn().at(now));
            }
        }
    }

    fn tick(&mut self, now: u64, notes: &mut Vec<GestureOutput>) {
        self.gm.step(GestureInput::Tick(now), notes);
    }

    /// Depois de `SYN_DROPPED`: `held` é o `EVIOCGKEY` do mouse físico.
    fn resync(
        &mut self,
        held: &[u8; KEY_BYTES],
        now: u64,
        out: &mut Vec<Ev>,
        notes: &mut Vec<GestureOutput>,
    ) {
        let first = notes.len();
        let mut changed = false;
        for c in 0..KEY_CNT {
            let Ok(c16) = u16::try_from(c) else { break };
            if side(c16).is_some() {
                continue;
            }
            let (was, is) = (test_bit(&self.down, c), test_bit(held, c));
            if was != is {
                out.push(Ev::new(EV_KEY, c16, i32::from(is)).at(now));
                set_bit(&mut self.down, c16, is);
                changed = true;
            }
        }
        if changed {
            out.push(Ev::syn().at(now));
        }
        self.gm.step(
            GestureInput::Resync {
                back_held: test_bit(held, usize::from(BTN_SIDE)),
                forward_held: test_bit(held, usize::from(BTN_EXTRA)),
                now,
            },
            notes,
        );
        self.apply(first, notes, now, out);
    }

    fn shutdown(&mut self, now: u64, out: &mut Vec<Ev>, notes: &mut Vec<GestureOutput>) {
        let first = notes.len();
        self.gm.step(GestureInput::Shutdown(now), notes);
        self.apply(first, notes, now, out);
    }

    /// Transforma as saídas da máquina a partir de `notes[first..]` em eventos do clone.
    fn apply(&mut self, first: usize, notes: &[GestureOutput], t: u64, out: &mut Vec<Ev>) {
        for n in &notes[first..] {
            let (b, values): (SideButton, &[i32]) = match *n {
                GestureOutput::Click { button, .. } => (button, &[1, 0]),
                GestureOutput::Press(button) => (button, &[1]),
                GestureOutput::Release(button) => (button, &[0]),
                GestureOutput::LongStart { .. }
                | GestureOutput::LongEnd { .. }
                | GestureOutput::CapturedClick { .. }
                | GestureOutput::Wheel { .. } => continue,
            };
            let c = code_of(b);
            for &v in values {
                out.push(Ev::new(EV_KEY, c, v).at(t));
                out.push(Ev::syn().at(t));
                set_bit(&mut self.down, c, v != 0);
            }
        }
    }
}

// ================================================================================== sessão

/// Nome do clone uinput. O mouse real mantém o nome exato (spike 07): o KWin guarda velocidade,
/// aceleração e mão esquerda por nome de dispositivo, e o clone precisa herdar essas propriedades.
/// Só a fixture de teste (nome com [`FIXTURE_PREFIX`]) ganha sufixo, para o seletor por nome
/// exato não confundir a fixture com o próprio clone.
fn clone_name(source: &str) -> String {
    if source.starts_with(FIXTURE_PREFIX) {
        format!("{source} (clone)")
    } else {
        source.to_owned()
    }
}

/// Mouse agarrado + clone. A ordem dos campos garante, no `Drop`: soltar o grab (e desregistrar
/// do watchdog), fechar o mouse e só então destruir o clone.
#[derive(Debug)]
struct Session<'a> {
    _grab: GrabGuard<'a>,
    src: File,
    clone: Uinput,
    name: String,
    /// Eventos pós-grab lidos na fronteira, ainda não processados.
    backlog: Vec<Ev>,
}

/// `EVIOCGRAB` vigiado: o fd é registrado no watchdog antes do ioctl e só sai dele depois do
/// ungrab, então não há janela com grab ativo e sem vigilância.
#[derive(Debug)]
struct GrabGuard<'a> {
    fd: RawFd,
    wd: &'a Watchdog,
}

impl<'a> GrabGuard<'a> {
    /// Devolve o guarda e o instante (µs, monotônico) logo antes do ioctl. `None` = o watchdog
    /// disparou durante a aquisição (e o grab já foi solto) ou a captura foi parada.
    fn new(fd: RawFd, wd: &'a Watchdog) -> io::Result<Option<(Self, u64)>> {
        if !wd.set_grab(fd) {
            return Ok(None);
        }
        let before = sys::now_us();
        if let Err(e) = (wd.engage)(fd) {
            wd.clear_grab();
            return Err(if e.raw_os_error() == Some(libc::EBUSY) {
                io::Error::new(
                    io::ErrorKind::ResourceBusy,
                    "outro processo já agarrou o mouse (EBUSY); aguardando o mouse ser reconectado",
                )
            } else {
                e
            });
        }
        // Antes de qualquer leitura ou log.
        if !wd.confirm(fd) {
            return Ok(None);
        }
        Ok(Some((GrabGuard { fd, wd }, before)))
    }
}

impl GrabGuard<'_> {
    /// Solta com o fd ainda em uso. No erro, quem chama **tem** de fechar o descritor.
    fn release(self) -> io::Result<()> {
        let result = self.wd.try_ungrab(self.fd).map(drop);
        self.wd.clear_grab();
        // Já solto (ou a cargo do fechamento do fd): o `Drop` não repete o ioctl.
        std::mem::forget(self);
        result
    }
}

impl Drop for GrabGuard<'_> {
    /// Usado quando o fd é fechado logo em seguida (ordem dos campos de [`Session`]). Sem log
    /// aqui: o grab ainda pode estar ativo, e só o fechamento do fd o garante solto.
    fn drop(&mut self) {
        if let Err(error) = self.wd.try_ungrab(self.fd) {
            let code = error.raw_os_error().unwrap_or(-1);
            self.wd.close_error.store(code, Ordering::SeqCst);
        }
        self.wd.clear_grab();
    }
}

/// Resultado da leitura na fronteira do grab.
#[derive(Debug, Default, PartialEq, Eq)]
struct Boundary {
    /// Botões/teclas que o compositor viu pressionar no nó físico e ainda não viu soltar.
    compositor_down: bool,
    /// Houve transição de botão na janela ambígua do ioctl (pode ou não ter ido ao compositor).
    ambiguous_key: bool,
    /// O buffer transbordou (`SYN_DROPPED`): decidir pelo `EVIOCGKEY`.
    dropped: bool,
}

/// Separa eventos lidos na fronteira do grab pelo timestamp (relógio monotônico, o mesmo de
/// `now_us`): `<= before` já foi entregue ao compositor (só atualiza `down`); `> after` é só
/// nosso e vai para `post`; entre os dois é ambíguo: movimento segue para `post` (no pior caso um
/// pixel duplicado), botão marca `ambiguous_key` (o chamador refaz o grab).
fn split_at_grab(
    evs: &[Ev],
    before: u64,
    after: u64,
    down: &mut [u8; KEY_BYTES],
    post: &mut Vec<Ev>,
    b: &mut Boundary,
) {
    for e in evs {
        if e.kind == EV_SYN && e.code == SYN_DROPPED {
            b.dropped = true;
            continue;
        }
        let t = e.time_us();
        if t <= before {
            if e.kind == EV_KEY {
                set_bit(down, e.code, e.value != 0);
            }
        } else if t <= after && e.kind == EV_KEY {
            b.ambiguous_key = true;
        } else {
            post.push(*e);
        }
    }
    b.compositor_down = down.iter().any(|&x| x != 0);
}

fn read_all(fd: RawFd, into: &mut Vec<Ev>) -> io::Result<()> {
    let mut buf = [Ev::default(); 64];
    loop {
        let n = sys::read_events(fd, &mut buf)?;
        if n == 0 {
            return Ok(());
        }
        into.extend_from_slice(&buf[..n]);
    }
}

/// Resultado de [`acquire`].
#[derive(Debug)]
enum Acquired<'a> {
    Session(Session<'a>),
    /// Parada ou pausa pedida antes do grab.
    Aborted,
    /// O watchdog disparou durante a aquisição; o grab já saiu.
    Stalled,
}

fn acquire<'a>(
    opts: &Options,
    shared: &'a Shared,
    tr: &mut Translator,
) -> io::Result<Acquired<'a>> {
    #[cfg(test)]
    shared.acquires.fetch_add(1, Ordering::SeqCst);
    let node = resolve(opts)?;
    let (src, source_name) = open_mouse(&node, opts)?;
    let fd = src.as_raw_fd();
    sys::set_monotonic_clock(fd)?;
    let mut caps = Caps::read(fd)?;
    caps.name = clone_name(&source_name);
    // (1) clone antes de qualquer grab; (2) assentar
    let clone = Uinput::create(&caps)?;
    *lock(&shared.clone_node) = clone.event_node().ok();
    if shared.sleep_or_stop(opts.settle) {
        return Ok(Acquired::Aborted);
    }
    // (3) grab só com todos os botões soltos (senão o compositor fica com um botão preso)
    let any_held = || sys::keys_held(fd).map(|k| k.iter().any(|&b| b != 0));
    let mut evs = Vec::new();
    let (grab, backlog) = loop {
        if apply_cmds(shared, tr) == Some(End::Stop) || tr.suspended {
            return Ok(Acquired::Aborted);
        }
        if any_held()? {
            // No retorno, esperar a soltura sem agarrar um botão já visto pelo compositor.
            let mut fds = [pollin(fd), pollin(shared.wake.fd())];
            sys::poll(&mut fds, None)?;
            evs.clear();
            read_all(fd, &mut evs)?;
            continue;
        }
        // (4) fronteira: tudo lido até aqui o compositor já recebeu; só serve para saber se ele
        // ainda vê algum botão pressionado no nó físico.
        let mut down = [0u8; KEY_BYTES];
        evs.clear();
        read_all(fd, &mut evs)?;
        let Some((g, before)) = GrabGuard::new(fd, &shared.wd)? else {
            // `src` e o clone caem aqui
            return Ok(if shared.stopping() {
                Acquired::Aborted
            } else {
                Acquired::Stalled
            });
        };
        let after = sys::now_us();
        #[cfg(test)]
        if !opts.stall_after_grab.is_zero() {
            std::thread::sleep(opts.stall_after_grab);
        }
        read_all(fd, &mut evs)?;
        let (mut post, mut b) = (Vec::new(), Boundary::default());
        split_at_grab(&evs, before, after, &mut down, &mut post, &mut b);
        let compositor_holds = if b.dropped {
            // sem a sequência completa, o snapshot do kernel decide
            any_held()?
        } else {
            b.compositor_down || b.ambiguous_key
        };
        if compositor_holds {
            // Um botão mudou bem na hora do grab: soltar e tentar de novo, para o compositor
            // nunca ficar com um botão preso no nó físico.
            tracing::debug!(?b, "botão na fronteira do grab; refazendo");
            // Erro: sair daqui fecha `src`, o que solta o grab.
            g.release()?;
            continue;
        }
        break (g, post);
    };
    Ok(Acquired::Session(Session {
        _grab: grab,
        src,
        clone,
        name: source_name,
        backlog,
    }))
}

#[derive(Debug, PartialEq, Eq)]
enum End {
    Paused,
    Stop,
    Disconnected,
    Stalled,
}

/// Latência de repasse (timestamp evdev → depois do `write` no clone), em µs, sem alocar.
#[derive(Debug)]
struct LatencyHist {
    buckets: [u32; 1001], // 0..=999 µs exatos; o último = 1 ms ou mais
    n: u64,
}

impl LatencyHist {
    fn new() -> Self {
        LatencyHist {
            buckets: [0; 1001],
            n: 0,
        }
    }
    fn add(&mut self, us: u64) {
        let i = usize::try_from(us).unwrap_or(usize::MAX).min(1000);
        self.buckets[i] = self.buckets[i].saturating_add(1);
        self.n += 1;
    }
    fn percentile(&self, p: f64) -> u64 {
        let target = ((self.n as f64) * p / 100.0).ceil().max(1.0) as u64;
        let mut acc = 0u64;
        for (i, &c) in self.buckets.iter().enumerate() {
            acc += u64::from(c);
            if acc >= target {
                return i as u64;
            }
        }
        0
    }
}

fn send_notes(tx: &Sender<DaemonEvent>, notes: &mut Vec<GestureOutput>) -> bool {
    for n in notes.drain(..) {
        let ev = match n {
            GestureOutput::LongStart { button, held_us } => {
                tracing::debug!(?button, held_us, "pressionamento longo");
                DaemonEvent::LongStart(button)
            }
            GestureOutput::LongEnd { button, held_us } => {
                tracing::debug!(?button, held_us, "fim do pressionamento longo");
                DaemonEvent::LongEnd(button)
            }
            GestureOutput::CapturedClick { button, held_us } => {
                tracing::debug!(?button, held_us, "clique curto retido");
                DaemonEvent::CapturedClick(button)
            }
            GestureOutput::Wheel { button, steps } => DaemonEvent::Wheel { button, steps },
            _ => continue,
        };
        if tx.send(ev).is_err() {
            return false; // o daemon foi embora
        }
    }
    true
}

fn apply_cmds(shared: &Shared, tr: &mut Translator) -> Option<End> {
    let mut end = None;
    for c in shared.take_cmds() {
        match c {
            Cmd::Suspended(on) => {
                tr.suspended = on;
                if on {
                    // Mesmo se uma retomada já entrou na fila, descartar o grab anterior.
                    end = Some(End::Paused);
                }
            }
            Cmd::Enabled(on) => tr.gm.set_enabled(on),
            Cmd::Threshold(ms) => tr.gm.set_threshold_ms(ms),
            Cmd::LongPress(b, on) => tr.gm.set_long_press(b, on),
            Cmd::ClickCapture(on) => tr.gm.set_click_capture(on, sys::now_us()),
            Cmd::ReplayClick(b) => tr.replays.push(b),
            Cmd::WheelHold(b, on) => tr.gm.set_wheel_hold(b, on),
            Cmd::Stop => return Some(End::Stop),
            #[cfg(test)]
            Cmd::Stall(d) => std::thread::sleep(d),
            #[cfg(test)]
            Cmd::Panic => panic!("panic de teste na thread de captura"),
        }
    }
    if shared.stopping() {
        Some(End::Stop)
    } else {
        end
    }
}

fn run_session(
    s: &Session<'_>,
    tr: &mut Translator,
    shared: &Shared,
    tx: &Sender<DaemonEvent>,
) -> io::Result<End> {
    let (mut out, mut notes) = (Vec::<Ev>::with_capacity(256), Vec::new());
    let mut hist = LatencyHist::new();
    tr.new_session();
    let end = session_loop(s, tr, shared, tx, &mut out, &mut notes, &mut hist);
    // Fim da sessão, por qualquer motivo (inclusive erro de E/S): termina gestos em andamento
    // (LongEnd, para ninguém esperar um fim que não vem) e solta repassados no clone.
    // Na pausa o daemon já cancelou os gestos; não enviar LongEnd, que concluiria um ditado.
    out.clear();
    notes.clear();
    tr.shutdown(sys::now_us(), &mut out, &mut notes);
    let _ = s.clone.write(&out);
    if !matches!(end, Ok(End::Paused)) {
        let _ = send_notes(tx, &mut notes);
    }
    tracing::info!(
        device = %s.name,
        frames = hist.n,
        p50_us = hist.percentile(50.0),
        p99_us = hist.percentile(99.0),
        "sessão de captura encerrada"
    );
    end
}

fn session_loop(
    s: &Session<'_>,
    tr: &mut Translator,
    shared: &Shared,
    tx: &Sender<DaemonEvent>,
    out: &mut Vec<Ev>,
    notes: &mut Vec<GestureOutput>,
    hist: &mut LatencyHist,
) -> io::Result<End> {
    let fd = s.src.as_raw_fd();
    let mut buf = [Ev::default(); 64];
    if let Some(end) = apply_cmds(shared, tr) {
        return Ok(end);
    }
    // Eventos pós-grab lidos na fronteira: processados antes do primeiro `poll`.
    for ev in &s.backlog {
        if tr.feed(*ev, out, notes) {
            let held = sys::keys_held(fd)?;
            tr.resync(&held, sys::now_us(), out, notes);
        }
    }
    let end = 'main: loop {
        if shared.wd.lost() {
            // o watchdog soltou o grab antes (ou durante) a fronteira
            break End::Stalled;
        }
        if !out.is_empty() {
            if s.clone.write(out).is_err() {
                break End::Disconnected;
            }
            out.clear();
        }
        if !send_notes(tx, notes) {
            break End::Stop;
        }
        let timeout = tr
            .gm
            .next_deadline()
            .map(|d| Duration::from_micros(d.saturating_sub(sys::now_us())));
        let mut fds = [pollin(fd), pollin(shared.wake.fd())];
        shared.wd.idle();
        sys::poll(&mut fds, timeout)?;
        if !shared.wd.busy() {
            break End::Stalled;
        }
        if fds[1].revents != 0
            && let Some(end) = apply_cmds(shared, tr)
        {
            break end;
        }
        if shared.wd.lost() {
            break End::Stalled;
        }
        tr.flush_replays(sys::now_us(), out);
        if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            break End::Disconnected;
        }
        if fds[0].revents & libc::POLLIN != 0 {
            loop {
                let n = match sys::read_events(fd, &mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.raw_os_error() == Some(libc::ENODEV) => {
                        break 'main End::Disconnected;
                    }
                    Err(e) => return Err(e),
                };
                for ev in &buf[..n] {
                    if tr.feed(*ev, out, notes) {
                        tracing::warn!("SYN_DROPPED: resync do estado dos botões");
                        let held = sys::keys_held(fd)?;
                        tr.resync(&held, sys::now_us(), out, notes);
                    }
                }
            }
        }
        tr.tick(sys::now_us(), notes);
        if shared.wd.lost() {
            // o watchdog soltou o grab no meio do lote: o compositor já recebe o mouse direto,
            // então nada pode sair pelo clone (duplicaria o movimento)
            break End::Stalled;
        }
        if !out.is_empty() {
            s.clone.write(out)?;
            let t = sys::now_us();
            let mut in_rel = false;
            for e in out.iter() {
                if e.kind == EV_REL && !in_rel {
                    in_rel = true;
                    hist.add(t.saturating_sub(e.time_us()));
                }
                if e.kind == EV_SYN && e.code == SYN_REPORT {
                    in_rel = false;
                }
            }
            out.clear();
        }
        if !send_notes(tx, notes) {
            break End::Stop;
        }
    };
    Ok(end)
}

fn capture_thread(opts: &Options, shared: &Shared, tx: &Sender<DaemonEvent>, suspended: bool) {
    // O tradutor vive fora do `catch_unwind`: depois de um panic ainda dá para encerrar os gestos.
    let mut tr = Translator::new(opts.threshold_ms);
    tr.suspended = suspended;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        capture_loop(opts, shared, tx, &mut tr);
    }));
    shared.wd.clear_grab();
    if result.is_err() {
        // Os guardas (grab e clone) já foram soltos pelo unwind.
        finish_gestures(&mut tr, tx);
        let _ = tx.send(integration_error(
            "panic na thread de captura; grab solto, captura desligada".into(),
        ));
    }
    shared.mark_done();
}

/// Depois de um panic: `LongEnd` para todo botão em gesto longo, antes do `IntegrationError`.
/// Os `Release` de botões repassados não têm mais para onde ir (o clone foi destruído no unwind,
/// e o compositor solta os botões de um dispositivo removido).
fn finish_gestures(tr: &mut Translator, tx: &Sender<DaemonEvent>) {
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    tr.shutdown(sys::now_us(), &mut out, &mut notes);
    let _ = send_notes(tx, &mut notes);
}

fn capture_loop(opts: &Options, shared: &Shared, tx: &Sender<DaemonEvent>, tr: &mut Translator) {
    let watch = DirWatch::new(Path::new("/dev/input"));
    if let Err(e) = &watch {
        tracing::warn!(error = %e, "inotify em /dev/input indisponível: sem hotplug");
    }
    let mut stalls = 0u32;
    let mut last_err: Option<String> = None;
    loop {
        if apply_cmds(shared, tr) == Some(End::Stop) {
            return;
        }
        if tr.suspended {
            // Enquanto pausado, nem hotplug inicia uma captura.
            if sys::poll(&mut [pollin(shared.wake.fd())], None).is_err() {
                return;
            }
            continue;
        }
        if let Ok(w) = &watch {
            w.drain();
        }
        match acquire(opts, shared, tr) {
            Ok(Acquired::Aborted) => continue,
            Ok(Acquired::Stalled) => {
                let _ = tx.send(integration_error(
                    "aquisição do grab travou; mouse solto".into(),
                ));
                if back_off_after_stall(shared, tx, &mut stalls) {
                    return;
                }
                continue;
            }
            Ok(Acquired::Session(s)) => {
                last_err = None;
                tracing::info!(device = %s.name, "mouse agarrado");
                let end = run_session(&s, tr, shared, tx);
                drop(s); // solta o grab e destrói o clone
                let code = shared.wd.close_error.swap(0, Ordering::SeqCst);
                if code != 0 {
                    let error = io::Error::from_raw_os_error(code);
                    tracing::error!(%error, "ungrab falhou; o fechamento do descritor soltou o grab");
                }
                match end {
                    Ok(End::Stop) => return,
                    Ok(End::Paused) => continue,
                    Ok(End::Disconnected) => {
                        let _ = tx.send(integration_error("mouse desconectado".into()));
                    }
                    Ok(End::Stalled) => {
                        if back_off_after_stall(shared, tx, &mut stalls) {
                            return;
                        }
                        continue;
                    }
                    Err(e) => {
                        let _ = tx.send(integration_error(format!("captura: {e}")));
                    }
                }
            }
            Err(e) => {
                let msg = e.to_string();
                if last_err.as_deref() != Some(msg.as_str()) {
                    tracing::warn!(error = %msg, "mouse indisponível; aguardando");
                    let _ = tx.send(integration_error(msg.clone()));
                    last_err = Some(msg);
                }
            }
        }
        // Espera um mouse aparecer de verdade (inotify) ou um comando; sem inotify, desiste.
        // O próprio clone (criado e destruído em `acquire`) e outros nós virtuais não contam:
        // senão um EBUSY viraria um laço de tentativas a cada ~500 ms.
        let Ok(w) = &watch else { return };
        let own_clone = lock(&shared.clone_node).take();
        loop {
            let mut fds = [pollin(w.fd()), pollin(shared.wake.fd())];
            if sys::poll(&mut fds, None).is_err() {
                return;
            }
            if fds[1].revents != 0 {
                match apply_cmds(shared, tr) {
                    Some(End::Stop) => return,
                    Some(End::Paused) => break,
                    _ => {}
                }
            }
            if fds[0].revents != 0 {
                let events = w.take_events();
                if !events
                    .iter()
                    .any(|(_, n)| hotplug_relevant(n, own_clone.as_deref(), opts.allow_virtual))
                {
                    continue;
                }
                // o udev aplica a ACL logo depois de criar o nó: dá um instante
                if shared.sleep_or_stop(Duration::from_millis(200)) {
                    return;
                }
                w.drain();
                break;
            }
        }
    }
}

/// Conta um travamento e espera antes de agarrar de novo. `true` = encerrar a captura.
fn back_off_after_stall(shared: &Shared, tx: &Sender<DaemonEvent>, stalls: &mut u32) -> bool {
    *stalls += 1;
    if *stalls >= MAX_STALLS {
        let _ = tx.send(integration_error(format!(
            "watchdog acionado {stalls} vezes; captura desligada"
        )));
        return true;
    }
    shared.sleep_or_stop(STALL_BACKOFF)
}

/// Uma notificação de `/dev/input` pode trazer um mouse novo? Só nós `eventN` que existem, não
/// são o nosso clone e são físicos (nos testes, virtuais também contam, menos o clone).
fn hotplug_relevant(name: &str, own_clone: Option<&Path>, allow_virtual: bool) -> bool {
    if !name.starts_with("event") {
        return false;
    }
    let node = Path::new("/dev/input").join(name);
    if !node.exists() {
        return false;
    }
    if is_virtual(&node) {
        allow_virtual && own_clone != Some(node.as_path())
    } else {
        true
    }
}

// ================================================================================= testes

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    use std::sync::mpsc::Receiver;

    use super::*;
    use toolbox_core::gesture::GestureOutput as O;

    const BTN_RIGHT: u16 = 0x111;
    const REL_WHEEL: u16 = 0x08;
    const REL_WHEEL_HI_RES: u16 = 0x0b;

    const MS: u64 = 1000;

    // Bitmaps reais da máquina de desenvolvimento (/proc/bus/input/devices, 2026-12-02).
    const MOUSE_KEY: &str = "ffff0000 0 0 0 0";
    const MOUSE_REL: &str = "1943";
    const KBD_KEY: &str = "1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe";

    #[test]
    fn real_mouse_clone_keeps_the_exact_name_and_fixture_clone_gets_a_suffix() {
        assert_eq!(clone_name("Logitech G502"), "Logitech G502");
        assert_eq!(
            clone_name("ToolBox Teste mouse 7"),
            "ToolBox Teste mouse 7 (clone)"
        );
    }

    #[test]
    fn reserved_mouse_name_is_rejected_even_with_mouse_capabilities() {
        assert_eq!(
            judge(
                "ToolBox controle-mouse",
                None,
                false,
                MOUSE_KEY,
                MOUSE_REL,
                "0",
                false
            ),
            Verdict::ReservedName
        );
        assert_eq!(
            judge(
                "Mouse físico",
                None,
                false,
                MOUSE_KEY,
                MOUSE_REL,
                "0",
                false
            ),
            Verdict::Ok
        );
        assert_eq!(
            judge(
                "ToolBox teste",
                Some("ToolBox teste"),
                false,
                MOUSE_KEY,
                MOUSE_REL,
                "0",
                false
            ),
            Verdict::Ok
        );
    }

    #[test]
    fn real_gaming_mouse_is_accepted_and_others_refused() {
        assert_eq!(
            judge("Mouse", None, false, MOUSE_KEY, MOUSE_REL, "0", false),
            Verdict::Ok
        );
        assert_eq!(
            judge("Mouse", None, true, MOUSE_KEY, MOUSE_REL, "0", false),
            Verdict::Virtual
        );
        assert_eq!(
            judge("Mouse", None, false, KBD_KEY, "0", "0", false),
            Verdict::NoRelXY
        );
        assert_eq!(
            judge("Mouse", None, false, "0", "0", "10000000000", false),
            Verdict::NoRelXY
        );
        assert_eq!(
            judge(
                "Mouse",
                None,
                false,
                MOUSE_KEY,
                MOUSE_REL,
                "10000000000",
                false
            ),
            Verdict::HasAbs
        );
        assert_eq!(
            judge("Mouse", None, false, "70000 0 0 0 0", "3", "0", false),
            Verdict::NoSideButtons
        );
        assert_eq!(
            judge("Mouse", None, false, "180000 0 0 0 0", "3", "0", false),
            Verdict::NoLeft
        );
    }

    #[test]
    fn hybrid_mouse_with_keyboard_is_refused() {
        // botões do mouse + KEY_A (bit 30) no mesmo nó
        let hybrid = "ffff0000 0 0 0 40000000";
        assert_eq!(
            judge("Mouse", None, false, hybrid, MOUSE_REL, "0", false),
            Verdict::TypingKeys
        );
        // KEY_ENTER (28), KEY_SPACE (57) e dígito 1 (2), cada um sozinho, também recusam
        for bit in [28u32, 57, 2] {
            let word0 = format!("{:x}", 1u64 << bit);
            let key = format!("ffff0000 0 0 0 {word0}");
            assert_eq!(
                judge("Mouse", None, false, &key, MOUSE_REL, "0", false),
                Verdict::TypingKeys,
                "bit {bit}"
            );
        }
        // o udev diz teclado: recusa mesmo sem teclas de digitação visíveis
        assert_eq!(
            judge("Mouse", None, false, MOUSE_KEY, MOUSE_REL, "0", true),
            Verdict::UdevKeyboard
        );
        // teclas multimídia (KEY_VOLUMEUP = 115) não são digitação
        // palavras da mais significativa para a menos: a palavra 1 guarda as teclas 64..127
        let media = format!("ffff0000 0 0 {:x} 0", 1u64 << (115 - 64));
        assert_eq!(
            judge("Mouse", None, false, &media, MOUSE_REL, "0", false),
            Verdict::Ok
        );
    }

    #[test]
    fn grab_boundary_keeps_post_grab_events_and_flags_compositor_state() {
        let (before, after) = (1_000, 1_100);
        let press = |code, v, t| Ev::new(EV_KEY, code, v).at(t);
        // pré-grab: clique completo (compositor viu os dois); pós-grab: clique e movimento
        let evs = [
            press(BTN_LEFT, 1, 500),
            Ev::syn().at(500),
            press(BTN_LEFT, 0, 600),
            Ev::syn().at(600),
            press(BTN_LEFT, 1, 1_200),
            Ev::syn().at(1_200),
            Ev::new(EV_REL, REL_X, 3).at(1_300),
            Ev::syn().at(1_300),
        ];
        let (mut down, mut post, mut b) = ([0; KEY_BYTES], Vec::new(), Boundary::default());
        split_at_grab(&evs, before, after, &mut down, &mut post, &mut b);
        assert_eq!(b, Boundary::default(), "nada preso no compositor");
        assert_eq!(post, evs[4..].to_vec(), "o press pós-grab não se perde");

        // press antes do grab sem release: o compositor ficaria com o botão preso
        let (mut down, mut post, mut b) = ([0; KEY_BYTES], Vec::new(), Boundary::default());
        split_at_grab(&evs[..2], before, after, &mut down, &mut post, &mut b);
        assert!(b.compositor_down);

        // botão dentro da janela do ioctl: ambíguo; movimento ambíguo segue
        let evs = [
            press(BTN_SIDE, 1, 1_050),
            Ev::new(EV_REL, REL_Y, 1).at(1_050),
            Ev::syn().at(1_050),
        ];
        let (mut down, mut post, mut b) = ([0; KEY_BYTES], Vec::new(), Boundary::default());
        split_at_grab(&evs, before, after, &mut down, &mut post, &mut b);
        assert!(b.ambiguous_key);
        assert_eq!(post.len(), 2);

        // buffer transbordou
        let evs = [Ev::new(EV_SYN, SYN_DROPPED, 0).at(2_000)];
        let (mut down, mut post, mut b) = ([0; KEY_BYTES], Vec::new(), Boundary::default());
        split_at_grab(&evs, before, after, &mut down, &mut post, &mut b);
        assert!(b.dropped);
    }

    #[test]
    fn hotplug_ignores_non_event_and_vanished_nodes() {
        assert!(!hotplug_relevant("mouse0", None, false));
        assert!(!hotplug_relevant("by-id", None, true));
        assert!(
            !hotplug_relevant("event999999", None, true),
            "clone já destruído"
        );
    }

    fn feed_all(t: &mut Translator, evs: &[Ev]) -> (Vec<Ev>, Vec<GestureOutput>, bool) {
        let (mut out, mut notes, mut rs) = (Vec::new(), Vec::new(), false);
        for e in evs {
            rs |= t.feed(*e, &mut out, &mut notes);
        }
        (out, notes, rs)
    }

    fn kinds(evs: &[Ev]) -> Vec<(u16, u16, i32)> {
        evs.iter().map(|e| (e.kind, e.code, e.value)).collect()
    }

    #[test]
    fn motion_hires_wheel_and_other_buttons_pass_unchanged() {
        let mut t = Translator::new(250);
        let frame = [
            Ev::new(EV_REL, REL_X, 3).at(10),
            Ev::new(EV_REL, REL_Y, -2).at(10),
            Ev::new(EV_REL, REL_WHEEL, 1).at(10),
            Ev::new(EV_REL, REL_WHEEL_HI_RES, 120).at(10),
            Ev::new(EV_KEY, BTN_RIGHT, 1).at(10),
            Ev::syn().at(10),
        ];
        let (out, notes, _) = feed_all(&mut t, &frame);
        assert_eq!(out, frame.to_vec());
        assert!(notes.is_empty());
    }

    #[test]
    fn wheel_is_swallowed_only_while_the_shortcut_button_is_held() {
        let shared = Shared::new().unwrap();
        let mut t = Translator::new(250);
        shared.send(Cmd::WheelHold(SideButton::Forward, true));
        assert!(apply_cmds(&shared, &mut t).is_none());
        let wheel = |v: i32, at| {
            [
                Ev::new(EV_REL, REL_WHEEL, v).at(at),
                Ev::new(EV_REL, REL_WHEEL_HI_RES, v * 120).at(at),
                Ev::syn().at(at),
            ]
        };
        // Sem botão e ainda dentro do limiar: a roda é do app.
        let (out, _, _) = feed_all(&mut t, &wheel(-1, 0));
        assert_eq!(out.len(), 3);
        feed_all(
            &mut t,
            &[Ev::new(EV_KEY, BTN_EXTRA, 1).at(MS), Ev::syn().at(MS)],
        );
        let (out, notes, _) = feed_all(&mut t, &wheel(-1, 2 * MS));
        assert_eq!((out.len(), notes.len()), (3, 0));
        // Longo: engolida e avisada; o movimento do mesmo quadro segue.
        let mut notes = Vec::new();
        t.tick(300 * MS, &mut notes);
        let mut frame = vec![Ev::new(EV_REL, REL_X, 4).at(400 * MS)];
        frame.extend(wheel(1, 400 * MS));
        let (out, notes, _) = feed_all(&mut t, &frame);
        assert_eq!(
            kinds(&out),
            vec![(EV_REL, REL_X, 4), (EV_SYN, SYN_REPORT, 0)]
        );
        assert_eq!(
            notes,
            vec![O::Wheel {
                button: SideButton::Forward,
                steps: 1
            }]
        );
        // Soltou: a roda volta ao app na hora, sem depender do daemon.
        feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_EXTRA, 0).at(500 * MS),
                Ev::syn().at(500 * MS),
            ],
        );
        let (out, notes, _) = feed_all(&mut t, &wheel(-1, 600 * MS));
        assert_eq!((out.len(), notes.len()), (3, 0));
    }

    /// Translator com o "avançar" segurando um atalho, já em gesto longo.
    fn holding_shortcut() -> Translator {
        let mut t = Translator::new(250);
        t.gm.set_wheel_hold(SideButton::Forward, true);
        feed_all(
            &mut t,
            &[Ev::new(EV_KEY, BTN_EXTRA, 1).at(MS), Ev::syn().at(MS)],
        );
        t.tick(300 * MS, &mut Vec::new());
        assert_eq!(t.gm.wheel_owner(), Some(SideButton::Forward));
        t
    }

    /// Para o usuário clicar numa janela do seletor com o Alt ainda segurado.
    #[test]
    fn left_click_passes_through_while_shortcut_held() {
        let mut t = holding_shortcut();
        for (button, value, at) in [
            (BTN_LEFT, 1, 400 * MS),
            (BTN_LEFT, 0, 450 * MS),
            (BTN_RIGHT, 1, 500 * MS),
            (BTN_RIGHT, 0, 550 * MS),
        ] {
            let frame = [
                Ev::new(EV_MSC, crate::sys::MSC_SCAN, 0x90001).at(at),
                Ev::new(EV_KEY, button, value).at(at),
                Ev::syn().at(at),
            ];
            let (out, notes, _) = feed_all(&mut t, &frame);
            assert_eq!(out, frame.to_vec(), "no mesmo quadro, sem atraso");
            assert!(notes.is_empty());
        }
        // E o botão lateral continua soltando o atalho depois do clique.
        let (out, notes, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_EXTRA, 0).at(600 * MS),
                Ev::syn().at(600 * MS),
            ],
        );
        assert!(out.is_empty());
        assert!(matches!(
            notes[..],
            [O::LongEnd {
                button: SideButton::Forward,
                ..
            }]
        ));
    }

    #[test]
    fn pointer_motion_passes_through_while_held() {
        let mut t = holding_shortcut();
        let frame = [
            Ev::new(EV_REL, REL_X, 7).at(400 * MS),
            Ev::new(EV_REL, REL_Y, -3).at(400 * MS),
            Ev::syn().at(400 * MS),
        ];
        let (out, notes, _) = feed_all(&mut t, &frame);
        assert_eq!(out, frame.to_vec());
        assert!(notes.is_empty());
    }

    #[test]
    fn side_press_frame_is_swallowed_whole() {
        let mut t = Translator::new(250);
        let (out, _, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_MSC, crate::sys::MSC_SCAN, 0x90004),
                Ev::new(EV_KEY, BTN_SIDE, 1),
                Ev::syn(),
            ],
        );
        assert!(out.is_empty(), "nem o MSC_SCAN sozinho sai");
    }

    #[test]
    fn short_click_is_replayed_and_motion_in_same_frame_kept() {
        let mut t = Translator::new(250);
        let (out, notes, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_SIDE, 1).at(0),
                Ev::syn().at(0),
                Ev::new(EV_REL, REL_X, 1).at(100 * MS),
                Ev::new(EV_KEY, BTN_SIDE, 0).at(100 * MS),
                Ev::syn().at(100 * MS),
            ],
        );
        assert_eq!(
            kinds(&out),
            vec![
                (EV_REL, REL_X, 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_KEY, BTN_SIDE, 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_KEY, BTN_SIDE, 0),
                (EV_SYN, SYN_REPORT, 0),
            ]
        );
        assert!(matches!(notes[..], [O::Click { .. }]));
    }

    #[test]
    fn captured_click_never_reaches_clone_and_replay_sends_it_later() {
        let shared = Shared::new().unwrap();
        let mut t = Translator::new(250);
        shared.send(Cmd::ClickCapture(true));
        assert!(apply_cmds(&shared, &mut t).is_none());
        let (out, notes, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_SIDE, 1).at(0),
                Ev::syn().at(0),
                Ev::new(EV_KEY, BTN_SIDE, 0).at(80 * MS),
                Ev::syn().at(80 * MS),
            ],
        );
        assert!(out.is_empty(), "o voltar retido não chega ao app");
        assert!(matches!(
            notes[..],
            [O::CapturedClick {
                button: SideButton::Back,
                ..
            }]
        ));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut notes = notes;
        assert!(send_notes(&tx, &mut notes));
        assert_eq!(
            rx.try_recv().ok(),
            Some(DaemonEvent::CapturedClick(SideButton::Back))
        );
        // O daemon não tinha ditado a concluir: devolve o clique.
        shared.send(Cmd::ReplayClick(SideButton::Back));
        assert!(apply_cmds(&shared, &mut t).is_none());
        let mut out = Vec::new();
        t.flush_replays(90 * MS, &mut out);
        assert_eq!(
            kinds(&out),
            vec![
                (EV_KEY, BTN_SIDE, 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_KEY, BTN_SIDE, 0),
                (EV_SYN, SYN_REPORT, 0),
            ]
        );
        out.clear();
        t.flush_replays(91 * MS, &mut out);
        assert!(out.is_empty(), "cada reenvio sai uma vez");
        // Retenção desligada: o clique volta a ser repassado.
        shared.send(Cmd::ClickCapture(false));
        assert!(apply_cmds(&shared, &mut t).is_none());
        let (out, _, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_SIDE, 1).at(MS * 1000),
                Ev::syn().at(MS * 1000),
                Ev::new(EV_KEY, BTN_SIDE, 0).at(MS * 1050),
                Ev::syn().at(MS * 1050),
            ],
        );
        assert_eq!(out.len(), 4, "press+release do voltar");
    }

    #[test]
    fn long_never_reaches_clone_and_reports_start_end() {
        let mut t = Translator::new(250);
        let (mut out, mut notes, _) = feed_all(
            &mut t,
            &[Ev::new(EV_KEY, BTN_EXTRA, 1).at(0), Ev::syn().at(0)],
        );
        t.tick(260 * MS, &mut notes);
        for e in [
            Ev::new(EV_KEY, BTN_EXTRA, 0).at(400 * MS),
            Ev::syn().at(400 * MS),
        ] {
            t.feed(e, &mut out, &mut notes);
        }
        assert!(out.is_empty());
        assert!(matches!(
            notes[..],
            [
                O::LongStart {
                    button: SideButton::Forward,
                    ..
                },
                O::LongEnd {
                    button: SideButton::Forward,
                    ..
                }
            ]
        ));
    }

    #[test]
    fn disabled_gestures_pass_side_buttons_immediately() {
        let mut t = Translator::new(250);
        t.gm.set_enabled(false);
        let (out, _, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_MSC, crate::sys::MSC_SCAN, 0x90004).at(0),
                Ev::new(EV_KEY, BTN_SIDE, 1).at(0),
                Ev::syn().at(0),
            ],
        );
        assert_eq!(
            kinds(&out),
            vec![(EV_KEY, BTN_SIDE, 1), (EV_SYN, SYN_REPORT, 0)],
            "o press sai na hora, sem esperar o release"
        );
    }

    #[test]
    fn syn_dropped_discards_until_report_then_resync_fixes_stuck_left() {
        let mut t = Translator::new(250);
        let (out, _, rs) = feed_all(&mut t, &[Ev::new(EV_KEY, BTN_LEFT, 1), Ev::syn()]);
        assert_eq!(out.len(), 2);
        assert!(!rs);
        let (out, _, rs) = feed_all(
            &mut t,
            &[
                Ev::new(EV_SYN, SYN_DROPPED, 0),
                Ev::new(EV_REL, REL_X, 5),
                Ev::syn(),
            ],
        );
        assert!(
            out.is_empty(),
            "o quadro depois do SYN_DROPPED é descartado"
        );
        assert!(rs, "pede resync");
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        t.resync(&[0; KEY_BYTES], 5, &mut out, &mut notes);
        assert_eq!(
            kinds(&out),
            vec![(EV_KEY, BTN_LEFT, 0), (EV_SYN, SYN_REPORT, 0)]
        );
    }

    #[test]
    fn resync_turns_lost_side_release_into_click() {
        let mut t = Translator::new(250);
        feed_all(
            &mut t,
            &[Ev::new(EV_KEY, BTN_SIDE, 1).at(0), Ev::syn().at(0)],
        );
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        t.resync(&[0; KEY_BYTES], 90 * MS, &mut out, &mut notes);
        assert_eq!(
            kinds(&out),
            vec![
                (EV_KEY, BTN_SIDE, 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_KEY, BTN_SIDE, 0),
                (EV_SYN, SYN_REPORT, 0)
            ]
        );
    }

    #[test]
    fn shutdown_releases_passing_button_on_clone() {
        let mut t = Translator::new(250);
        t.gm.set_enabled(false);
        feed_all(&mut t, &[Ev::new(EV_KEY, BTN_EXTRA, 1), Ev::syn()]);
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        t.shutdown(5, &mut out, &mut notes);
        assert_eq!(
            kinds(&out),
            vec![(EV_KEY, BTN_EXTRA, 0), (EV_SYN, SYN_REPORT, 0)]
        );
    }

    #[test]
    fn control_channel_disables_long_press_per_button() {
        let shared = Shared::new().unwrap();
        let mut t = Translator::new(250);
        shared.send(Cmd::LongPress(SideButton::Forward, false));
        let mut p = [pollin(shared.wake.fd())];
        assert_eq!(
            sys::poll(&mut p, Some(Duration::ZERO)).unwrap(),
            1,
            "eventfd acorda o laço"
        );
        assert!(apply_cmds(&shared, &mut t).is_none());
        assert!(t.gm.gestures_on(SideButton::Back));
        assert!(!t.gm.gestures_on(SideButton::Forward));
        // avançar passa na hora; voltar continua pendente
        let (out, _, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_EXTRA, 1).at(0),
                Ev::new(EV_KEY, BTN_SIDE, 1).at(0),
                Ev::syn().at(0),
            ],
        );
        assert_eq!(
            kinds(&out),
            vec![(EV_KEY, BTN_EXTRA, 1), (EV_SYN, SYN_REPORT, 0)]
        );
        shared.send(Cmd::LongPress(SideButton::Forward, true));
        assert!(apply_cmds(&shared, &mut t).is_none());
        assert!(t.gm.gestures_on(SideButton::Forward));
    }

    #[test]
    fn finish_after_panic_ends_long_and_skips_pending() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut t = Translator::new(250);
        let now = sys::now_us();
        // voltar em gesto longo; avançar ainda pendente (abaixo do limiar)
        feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_SIDE, 1).at(now - 400 * MS),
                Ev::syn().at(now - 400 * MS),
            ],
        );
        let mut notes = Vec::new();
        t.tick(now, &mut notes);
        assert!(matches!(notes[..], [O::LongStart { .. }]));
        feed_all(
            &mut t,
            &[Ev::new(EV_KEY, BTN_EXTRA, 1).at(now), Ev::syn().at(now)],
        );
        finish_gestures(&mut t, &tx);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![DaemonEvent::LongEnd(SideButton::Back)]
        );
        // de novo: nada (a máquina já está ociosa)
        finish_gestures(&mut t, &tx);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn latency_histogram_percentiles() {
        let mut h = LatencyHist::new();
        for us in 1..=100 {
            h.add(us);
        }
        h.add(5_000);
        assert_eq!(h.percentile(50.0), 51);
        assert_eq!(h.percentile(99.0), 100);
        assert_eq!(h.percentile(100.0), 1000, "o último balde acumula ≥ 1 ms");
    }

    static EINTR_CALLS: AtomicU32 = AtomicU32::new(0);
    static EIO_DIED: AtomicU32 = AtomicU32::new(0);
    static FORCE_DIED: AtomicU32 = AtomicU32::new(0);
    static GUARD_DIED: AtomicU32 = AtomicU32::new(0);

    fn os_err(code: i32) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(code))
    }

    /// Trava o laço (simulado) com o fd agarrado e devolve o que o watchdog avisou.
    fn stall(wd: Watchdog) -> Vec<DaemonEvent> {
        let wd = Arc::new(wd);
        let (tx, rx) = std::sync::mpsc::channel();
        let t = {
            let wd = wd.clone();
            std::thread::spawn(move || wd.run(&tx))
        };
        wd.set_grab(1000);
        assert!(wd.confirm(1000));
        std::thread::sleep(STALL_LIMIT + Duration::from_millis(150));
        wd.stop();
        t.join().unwrap();
        rx.try_iter().collect()
    }

    #[test]
    fn watchdog_never_reports_release_when_ungrab_fails() {
        let events = stall(Watchdog::with_io(
            |_| os_err(libc::EIO),
            || {
                EIO_DIED.fetch_add(1, Ordering::SeqCst);
            },
        ));
        assert_eq!(EIO_DIED.load(Ordering::SeqCst), 1, "encerra o processo");
        assert!(events.is_empty(), "nada de sucesso: {events:?}");
    }

    #[test]
    fn watchdog_repeats_ungrab_on_eintr() {
        let events = stall(Watchdog::with_io(
            |_| {
                if EINTR_CALLS.fetch_add(1, Ordering::SeqCst) < 2 {
                    os_err(libc::EINTR)
                } else {
                    Ok(())
                }
            },
            || panic!("não deveria encerrar"),
        ));
        assert_eq!(EINTR_CALLS.load(Ordering::SeqCst), 3);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn forced_release_failure_terminates_and_returns_false() {
        let wd = Watchdog::with_io(
            |_| os_err(libc::EIO),
            || {
                FORCE_DIED.fetch_add(1, Ordering::SeqCst);
            },
        );
        watched(wd, |wd| {
            wd.set_grab(1000);
            assert!(wd.confirm(1000));
            assert!(!wd.force_release(Duration::from_millis(100)));
        });
        assert!(FORCE_DIED.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn gone_device_or_absent_grab_counts_as_released() {
        for f in [
            (|_| os_err(libc::ENODEV)) as fn(RawFd) -> io::Result<()>,
            |_| os_err(libc::EINVAL),
        ] {
            watched(
                Watchdog::with_io(f, || panic!("não deveria encerrar")),
                |wd| {
                    wd.set_grab(1000);
                    assert!(wd.confirm(1000));
                    assert!(wd.force_release(RELEASE_LIMIT));
                },
            );
        }
    }

    #[test]
    fn explicit_ungrab_failure_reaches_the_caller() {
        let wd = Watchdog::with_io(
            |_| os_err(libc::EIO),
            || {
                GUARD_DIED.fetch_add(1, Ordering::SeqCst);
            },
        );
        let guard = GrabGuard { fd: 1000, wd: &wd };
        let error = guard.release().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EIO));
        assert_eq!(
            GUARD_DIED.load(Ordering::SeqCst),
            0,
            "o fechamento do fd solta"
        );
    }

    fn mask(codes: &[u16]) -> [u8; KEY_BYTES] {
        let mut bits = [0u8; KEY_BYTES];
        for &c in codes {
            set_bit(&mut bits, c, true);
        }
        bits
    }

    #[test]
    fn opened_descriptor_with_typing_keys_is_refused() {
        let rel = mask(&[REL_X, REL_Y]);
        let mouse = [BTN_LEFT, BTN_SIDE, BTN_EXTRA];
        let check = |key: &[u8], udev_keyboard| {
            judge_bits("mouse", None, false, key, &rel, &[0; 8], udev_keyboard)
        };
        assert_eq!(check(&mask(&mouse), false), Verdict::Ok);
        assert_eq!(check(&mask(&mouse), true), Verdict::UdevKeyboard);
        // KEY_A, KEY_Z, KEY_Q, dígito 1, Enter e espaço
        for k in [30, 44, 16, 2, 28, 57] {
            let mut codes = mouse.to_vec();
            codes.push(k);
            assert_eq!(
                check(&mask(&codes), false),
                Verdict::TypingKeys,
                "tecla {k}"
            );
        }
    }

    /// Grab simulado: `held` diz se o kernel o daria como nosso.
    fn fake_ungrab(held: &AtomicBool) -> io::Result<()> {
        if held.swap(false, Ordering::SeqCst) {
            Ok(())
        } else {
            os_err(libc::EINVAL)
        }
    }

    fn past_stall() {
        std::thread::sleep(STALL_LIMIT + Duration::from_millis(150));
    }

    /// Roda o watchdog enquanto `body` usa o grab simulado; devolve o que ele avisou.
    fn watched(wd: Watchdog, body: impl FnOnce(&Watchdog)) -> Vec<DaemonEvent> {
        let wd = Arc::new(wd);
        let (tx, rx) = std::sync::mpsc::channel();
        let t = {
            let wd = wd.clone();
            std::thread::spawn(move || wd.run(&tx))
        };
        body(&wd);
        wd.stop();
        t.join().unwrap();
        rx.try_iter().collect()
    }

    #[test]
    fn watchdog_firing_before_the_grab_is_reconciled_when_the_ioctl_returns() {
        static HELD: AtomicBool = AtomicBool::new(false);
        let wd = Watchdog {
            engage: |_| {
                past_stall(); // barreira antes do EVIOCGRAB(1)
                HELD.store(true, Ordering::SeqCst);
                Ok(())
            },
            ..Watchdog::with_io(|_| fake_ungrab(&HELD), || panic!("não deveria encerrar"))
        };
        let events = watched(wd, |wd| {
            assert!(
                GrabGuard::new(1000, wd).unwrap().is_none(),
                "sessão perdida"
            );
            assert!(!HELD.load(Ordering::SeqCst), "solto já na volta do ioctl");
            assert_eq!(lock(&wd.st).grab_fd, -1);
        });
        assert!(
            events.is_empty(),
            "nada foi solto pelo watchdog: {events:?}"
        );
    }

    #[test]
    fn watchdog_keeps_watching_while_the_grab_ioctl_has_not_returned() {
        static HELD: AtomicBool = AtomicBool::new(false);
        let wd = Watchdog {
            engage: |_| {
                past_stall(); // o watchdog dispara sem haver grab
                HELD.store(true, Ordering::SeqCst);
                past_stall(); // o grab vale, mas o ioctl não voltou
                assert!(
                    !HELD.load(Ordering::SeqCst),
                    "o watchdog continuou vigiando"
                );
                Ok(())
            },
            ..Watchdog::with_io(|_| fake_ungrab(&HELD), || panic!("não deveria encerrar"))
        };
        let events = watched(wd, |wd| {
            assert!(GrabGuard::new(1000, wd).unwrap().is_none());
        });
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn watchdog_releases_a_confirmed_grab_delayed_after_the_return() {
        static HELD: AtomicBool = AtomicBool::new(false);
        let wd = Watchdog {
            engage: |_| {
                HELD.store(true, Ordering::SeqCst);
                Ok(())
            },
            ..Watchdog::with_io(|_| fake_ungrab(&HELD), || panic!("não deveria encerrar"))
        };
        let events = watched(wd, |wd| {
            let guard = GrabGuard::new(1000, wd).unwrap().expect("grab confirmado");
            past_stall();
            assert!(!HELD.load(Ordering::SeqCst));
            drop(guard);
        });
        assert_eq!(events.len(), 1);
    }

    fn wait_flag(flag: &AtomicBool) {
        let limit = Instant::now() + Duration::from_secs(10);
        while !flag.load(Ordering::SeqCst) {
            assert!(Instant::now() < limit, "sincronização não chegou");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// [`InputHandle`] de verdade (parada e watchdog) com uma thread de captura simulada.
    fn handle_with(
        wd: Watchdog,
        capture: impl FnOnce(&Shared) + Send + 'static,
    ) -> (InputHandle, Receiver<DaemonEvent>) {
        let mut shared = Shared::new().unwrap();
        shared.wd = wd;
        let shared = Arc::new(shared);
        let (tx, rx) = std::sync::mpsc::channel();
        let watchdog = {
            let shared = shared.clone();
            std::thread::spawn(move || shared.wd.run(&tx))
        };
        let capture = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                capture(&shared);
                shared.mark_done();
            })
        };
        let handle = InputHandle {
            shared,
            capture: Some(capture),
            watchdog: Some(watchdog),
        };
        (handle, rx)
    }

    #[test]
    fn a_grab_requested_after_the_stop_is_refused() {
        static CHECKED: AtomicBool = AtomicBool::new(false);
        static STOPPED: AtomicBool = AtomicBool::new(false);
        static ENGAGED: AtomicBool = AtomicBool::new(false);
        static REFUSED: AtomicBool = AtomicBool::new(false);
        static DONE: AtomicBool = AtomicBool::new(false);
        let wd = Watchdog {
            engage: |_| {
                ENGAGED.store(true, Ordering::SeqCst);
                Ok(())
            },
            ..Watchdog::with_io(|_| os_err(libc::EINVAL), || panic!("não deveria encerrar"))
        };
        let (handle, _rx) = handle_with(wd, |shared| {
            assert!(!shared.stopping(), "última consulta de parada");
            CHECKED.store(true, Ordering::SeqCst);
            wait_flag(&STOPPED); // parada inteira entre a consulta e o registro
            let refused = GrabGuard::new(1000, &shared.wd).unwrap().is_none();
            REFUSED.store(refused, Ordering::SeqCst);
            DONE.store(true, Ordering::SeqCst);
        });
        wait_flag(&CHECKED);
        handle.shutdown();
        STOPPED.store(true, Ordering::SeqCst);
        wait_flag(&DONE);
        assert!(REFUSED.load(Ordering::SeqCst));
        assert!(
            !ENGAGED.load(Ordering::SeqCst),
            "nenhum EVIOCGRAB após parar"
        );
    }

    #[test]
    fn a_pending_grab_stays_watched_after_the_stop() {
        static IN_IOCTL: AtomicBool = AtomicBool::new(false);
        static STOPPED: AtomicBool = AtomicBool::new(false);
        static HELD: AtomicBool = AtomicBool::new(false);
        static RELEASED: AtomicBool = AtomicBool::new(false);
        static DONE: AtomicBool = AtomicBool::new(false);
        let wd = Watchdog {
            engage: |_| {
                IN_IOCTL.store(true, Ordering::SeqCst);
                wait_flag(&STOPPED);
                HELD.store(true, Ordering::SeqCst); // vale depois da parada, sem voltar
                past_stall();
                RELEASED.store(!HELD.load(Ordering::SeqCst), Ordering::SeqCst);
                Ok(())
            },
            ..Watchdog::with_io(|_| fake_ungrab(&HELD), || panic!("não deveria encerrar"))
        };
        let (handle, _rx) = handle_with(wd, |shared| {
            assert!(GrabGuard::new(1000, &shared.wd).unwrap().is_none());
            DONE.store(true, Ordering::SeqCst);
        });
        wait_flag(&IN_IOCTL);
        let shared = handle.shared.clone();
        let t = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| handle.shutdown());
            // o ioctl só volta depois de a parada ter sido registrada
            let limit = Instant::now() + Duration::from_secs(10);
            while !lock(&shared.wd.st).stop {
                assert!(Instant::now() < limit);
                std::thread::sleep(Duration::from_millis(5));
            }
            STOPPED.store(true, Ordering::SeqCst);
        });
        assert!(
            t.elapsed() < STOP_TIMEOUT + RELEASE_LIMIT,
            "parada com prazo"
        );
        wait_flag(&DONE);
        assert!(RELEASED.load(Ordering::SeqCst), "vigiado depois da parada");
        assert!(!HELD.load(Ordering::SeqCst));
    }

    #[test]
    fn forced_stop_message_does_not_claim_a_release_that_did_not_happen() {
        assert!(forced_stop_message(true).contains("grab solto"));
        assert!(!forced_stop_message(false).contains("grab solto"));
    }

    const CHILD_ENV: &str = "TOOLBOX_TEST_CHILD";
    /// Saída do filho quando a parada **retorna** (70 é a saída de emergência).
    const RETURNED: i32 = 42;

    /// Entope o stderr do filho (ninguém lê o pipe): a escrita para com o lock na mão.
    fn block_stderr() {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .init();
        std::thread::spawn(|| {
            use std::io::Write as _;
            let _ = std::io::stderr().write_all(&vec![b'.'; 4 << 20]);
        });
        std::thread::sleep(Duration::from_millis(200));
    }

    /// Roda o teste `test` num processo filho, com prazo externo. `None` = travou.
    fn exit_code_in_child(test: &str) -> Option<i32> {
        let (_, module) = module_path!().split_once("::").unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg(format!("{module}::{test}"))
            .args(["--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_ENV, "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let limit = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return status.code();
            }
            if Instant::now() > limit {
                child.kill().unwrap(); // o filho que este teste criou
                child.wait().unwrap();
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn in_child() -> bool {
        std::env::var_os(CHILD_ENV).is_some()
    }

    fn sleep_forever() -> ! {
        loop {
            std::thread::park();
        }
    }

    /// Só no filho: para a captura e sai com [`RETURNED`] se a parada retornar.
    fn stop_and_report(handle: InputHandle) -> ! {
        handle.shutdown();
        // SAFETY: `_exit` não tem pré-condições; evita esperar as threads presas do filho.
        unsafe { libc::_exit(RETURNED) }
    }

    #[test]
    fn fatal_path_exits_even_with_blocked_stderr() {
        if in_child() {
            block_stderr();
            let wd = Watchdog::with_io(|_| os_err(libc::EIO), exit_to_release_grab);
            let (tx, _rx) = std::sync::mpsc::channel();
            wd.set_grab(1000);
            wd.run(&tx);
            return;
        }
        let code = exit_code_in_child("fatal_path_exits_even_with_blocked_stderr");
        assert_eq!(code, Some(70), "o processo encerra sem depender do log");
    }

    /// Como o mutex do evdev: o `EVIOCGRAB` preso segura também o ungrab.
    static DEVICE: Mutex<()> = Mutex::new(());

    #[test]
    fn stop_exits_when_the_ungrab_waits_for_a_stuck_grab_ioctl() {
        static IN_IOCTL: AtomicBool = AtomicBool::new(false);
        if in_child() {
            block_stderr();
            let wd = Watchdog {
                engage: |_| {
                    let _device = lock(&DEVICE);
                    IN_IOCTL.store(true, Ordering::SeqCst);
                    sleep_forever()
                },
                ..Watchdog::with_io(
                    |_| {
                        drop(lock(&DEVICE));
                        Ok(())
                    },
                    exit_to_release_grab,
                )
            };
            let (handle, _rx) = handle_with(wd, |shared| {
                let _ = GrabGuard::new(1000, &shared.wd);
            });
            wait_flag(&IN_IOCTL);
            stop_and_report(handle);
        }
        let code = exit_code_in_child("stop_exits_when_the_ungrab_waits_for_a_stuck_grab_ioctl");
        assert_eq!(code, Some(70));
    }

    #[test]
    fn stop_exits_when_the_watchdog_is_already_stuck_in_the_ungrab() {
        static IN_UNGRAB: AtomicBool = AtomicBool::new(false);
        if in_child() {
            block_stderr();
            let wd = Watchdog {
                engage: |_| Ok(()),
                ..Watchdog::with_io(
                    |_| {
                        IN_UNGRAB.store(true, Ordering::SeqCst);
                        sleep_forever()
                    },
                    exit_to_release_grab,
                )
            };
            let (handle, _rx) = handle_with(wd, |shared| {
                let _guard = GrabGuard::new(1000, &shared.wd);
                sleep_forever();
            });
            wait_flag(&IN_UNGRAB);
            stop_and_report(handle);
        }
        let code =
            exit_code_in_child("stop_exits_when_the_watchdog_is_already_stuck_in_the_ungrab");
        assert_eq!(code, Some(70));
    }

    #[test]
    fn stop_returns_when_stderr_is_blocked() {
        if in_child() {
            block_stderr();
            let wd = Watchdog::with_io(|_| os_err(libc::EINVAL), exit_to_release_grab);
            let (handle, _rx) = handle_with(wd, |_| sleep_forever());
            stop_and_report(handle);
        }
        let code = exit_code_in_child("stop_returns_when_stderr_is_blocked");
        assert_eq!(code, Some(RETURNED));
    }

    #[test]
    fn a_release_in_flight_keeps_the_fd_and_not_the_mutex() {
        static IN_UNGRAB: AtomicBool = AtomicBool::new(false);
        static GO: AtomicBool = AtomicBool::new(false);
        static CLEARED: AtomicBool = AtomicBool::new(false);
        let wd = Watchdog {
            engage: |_| Ok(()),
            ..Watchdog::with_io(
                |_| {
                    IN_UNGRAB.store(true, Ordering::SeqCst);
                    wait_flag(&GO);
                    Ok(())
                },
                || panic!("não deveria encerrar"),
            )
        };
        watched(wd, |wd| {
            assert!(wd.set_grab(1000));
            assert!(wd.confirm(1000));
            wait_flag(&IN_UNGRAB);
            let free = wd.st.try_lock().is_ok();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    if free {
                        wd.clear_grab(); // chamado antes de fechar o fd
                        CLEARED.store(true, Ordering::SeqCst);
                    }
                });
                std::thread::sleep(Duration::from_millis(100));
                let early = CLEARED.load(Ordering::SeqCst);
                GO.store(true, Ordering::SeqCst);
                assert!(free, "o mutex fica livre durante o ioctl");
                assert!(!early, "o fd só é liberado depois do ungrab");
            });
        });
    }

    #[test]
    fn watchdog_fires_only_when_busy_too_long() {
        let wd = Arc::new(Watchdog::with_io(
            |_| Ok(()),
            || panic!("não deveria encerrar"),
        ));
        let (tx, rx) = std::sync::mpsc::channel();
        let t = {
            let wd = wd.clone();
            std::thread::spawn(move || wd.run(&tx))
        };
        // fd fictício: o ungrab é simulado
        wd.set_grab(1000);
        // ocupado por pouco tempo, várias vezes: não dispara
        for _ in 0..5 {
            assert!(wd.busy());
            std::thread::sleep(Duration::from_millis(50));
            wd.idle();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(rx.try_recv().is_err());
        // ocupado por 400 ms: dispara
        wd.set_grab(1000);
        assert!(wd.busy());
        std::thread::sleep(Duration::from_millis(400));
        assert!(!wd.busy(), "o laço descobre que perdeu o grab");
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(DaemonEvent::IntegrationError {
                source: "input",
                ..
            })
        ));
        wd.stop();
        t.join().unwrap();
    }
}

/// Testes ao vivo em circuito fechado: um mouse FALSO (uinput) é a fonte, o clone é agarrado pelo
/// verificador, e nada chega ao desktop. Nunca toca no mouse real (`name_match` + fonte virtual).
/// Rodar: `cargo test -p toolbox-linux -- --ignored --test-threads=1`.
#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::sys::{InputId, MSC_SCAN};
    use std::sync::mpsc::{Receiver, channel};

    fn fake_caps(name: &str) -> Caps {
        Caps {
            name: name.into(),
            id: InputId {
                bustype: 0x06,
                vendor: 0x1234,
                product: 0x5678,
                version: 1,
            },
            keys: (BTN_LEFT..=0x117).collect(),
            rels: vec![REL_X, REL_Y, 0x06, 0x08, 0x0b, 0x0c],
            msc_scan: true,
            abs: Vec::new(),
        }
    }

    fn opts(name: &str) -> Options {
        Options {
            device: None,
            threshold_ms: 250,
            settle: SETTLE,
            allow_virtual: true,
            name_match: Some(name.into()),
            stall_after_grab: Duration::ZERO,
        }
    }

    /// A captura registrou o grab e o watchdog não o soltou. Usado nas esperas por "agarrou":
    /// sondar com `grabbed()` enquanto um `acquire` corre poderia causar EBUSY nele.
    fn engaged(h: &InputHandle) -> bool {
        let s = lock(&h.shared.wd.st);
        s.grab_fd >= 0 && !s.fired
    }

    fn wait_engaged(h: &InputHandle) -> bool {
        let ok = wait_until(Duration::from_secs(5), || engaged(h));
        // o fd é registrado logo antes do ioctl: dá tempo de o grab completar
        std::thread::sleep(Duration::from_millis(30));
        ok
    }

    fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < limit {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// `true` se alguém segura o grab do nó (testa com grab+ungrab instantâneo).
    fn grabbed(node: &Path) -> bool {
        let Ok(f) = sys::open_evdev(node, false) else {
            return false;
        };
        if sys::grab(f.as_raw_fd(), true).is_ok() {
            let _ = sys::grab(f.as_raw_fd(), false);
            false
        } else {
            true
        }
    }

    struct Fake {
        dev: Uinput,
        node: PathBuf,
    }

    impl Fake {
        fn new(name: &str) -> Fake {
            crate::gamepad::check_fixture_guard(None).expect("proteção das fixtures de entrada");
            let dev = Uinput::create_fixture(&fake_caps(name)).expect("uinput");
            let node = dev.event_node().expect("nó do falso");
            assert!(
                wait_until(Duration::from_secs(3), || sys::open_evdev(&node, false)
                    .is_ok()),
                "ACL do udev no falso"
            );
            Fake { dev, node }
        }
        fn frame(&self, evs: &[Ev]) {
            let mut v = evs.to_vec();
            v.push(Ev::syn());
            self.dev.write(&v).expect("write no falso");
        }
        fn button(&self, code: u16, value: i32) {
            self.frame(&[
                Ev::new(EV_MSC, MSC_SCAN, 0x90000 + i32::from(code - BTN_LEFT) + 1),
                Ev::new(EV_KEY, code, value),
            ]);
        }
    }

    /// Agarra o clone e acumula o que ele emite (o compositor não recebe nada).
    struct Verifier {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<Vec<Ev>>>,
    }

    impl Verifier {
        fn new(node: &Path) -> Verifier {
            let mut f = None;
            assert!(wait_until(Duration::from_secs(3), || {
                f = sys::open_evdev(node, false).ok();
                f.is_some()
            }));
            let f = f.unwrap();
            sys::set_monotonic_clock(f.as_raw_fd()).unwrap();
            sys::grab(f.as_raw_fd(), true).expect("grab do clone");
            let stop = Arc::new(AtomicBool::new(false));
            let s2 = stop.clone();
            let thread = std::thread::spawn(move || {
                let mut all = Vec::new();
                let mut buf = [Ev::default(); 256];
                while !s2.load(Ordering::SeqCst) {
                    let mut p = [pollin(f.as_raw_fd())];
                    // timeout só para checar a parada (thread de teste)
                    if sys::poll(&mut p, Some(Duration::from_millis(20))).unwrap_or(0) > 0 {
                        if p[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                            break;
                        }
                        while let Ok(n) = sys::read_events(f.as_raw_fd(), &mut buf) {
                            if n == 0 {
                                break;
                            }
                            all.extend_from_slice(&buf[..n]);
                        }
                    }
                }
                all
            });
            Verifier {
                stop,
                thread: Some(thread),
            }
        }
        fn finish(mut self) -> Vec<Ev> {
            self.stop.store(true, Ordering::SeqCst);
            self.thread.take().unwrap().join().unwrap()
        }
    }

    fn keys(evs: &[Ev], code: u16) -> Vec<i32> {
        evs.iter()
            .filter(|e| e.kind == EV_KEY && e.code == code)
            .map(|e| e.value)
            .collect()
    }

    fn drain(rx: &Receiver<DaemonEvent>) -> Vec<DaemonEvent> {
        rx.try_iter().collect()
    }

    fn start(name: &str) -> (Fake, InputHandle, Receiver<DaemonEvent>, PathBuf) {
        let fake = Fake::new(name);
        let (tx, rx) = channel();
        let h = InputHandle::spawn_with(opts(name), tx, false).expect("spawn");
        assert!(wait_engaged(&h), "o engine agarrou o falso");
        let clone = lock(&h.shared.clone_node).clone().expect("nó do clone");
        (fake, h, rx, clone)
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn paused_ignores_gestures_but_keeps_short_clicks() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse pause{}", std::process::id());
        let (fake, h, rx, clone) = start(&name);
        let original_clone = Verifier::new(&clone);

        fake.button(BTN_EXTRA, 1);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            DaemonEvent::LongStart(SideButton::Forward)
        );
        h.set_suspended(true);
        assert!(wait_until(Duration::from_secs(2), || !engaged(&h)));
        let original = Verifier::new(&fake.node); // Só funciona se o ToolBox soltou o grab.
        fake.button(BTN_EXTRA, 0);
        fake.button(BTN_SIDE, 1);
        fake.button(BTN_SIDE, 0);
        fake.button(BTN_SIDE, 1);
        std::thread::sleep(Duration::from_millis(350));
        fake.button(BTN_SIDE, 0);
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            drain(&rx).is_empty(),
            "a pausa não gera gestos ou fim de ditado"
        );
        assert_eq!(keys(&original.finish(), BTN_SIDE), [1, 0, 1, 0]);
        assert!(keys(&original_clone.finish(), BTN_EXTRA).is_empty());

        h.set_suspended(false);
        assert!(wait_engaged(&h), "a captura volta sem reconectar o mouse");
        let clone = lock(&h.shared.clone_node).clone().expect("novo clone");
        let guard = Verifier::new(&clone);
        fake.button(BTN_SIDE, 1);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            DaemonEvent::LongStart(SideButton::Back)
        );
        fake.button(BTN_SIDE, 0);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            DaemonEvent::LongEnd(SideButton::Back)
        );
        h.shutdown();
        guard.finish();
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn live_gestures_controls_and_shutdown() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse g{}", std::process::id());
        let (fake, h, rx, clone) = start(&name);
        let ver = Verifier::new(&clone);

        // curto no voltar
        fake.button(BTN_SIDE, 1);
        std::thread::sleep(Duration::from_millis(100));
        fake.button(BTN_SIDE, 0);
        std::thread::sleep(Duration::from_millis(80));
        // longo no voltar
        fake.button(BTN_SIDE, 1);
        std::thread::sleep(Duration::from_millis(400));
        fake.button(BTN_SIDE, 0);
        std::thread::sleep(Duration::from_millis(80));
        let ev1 = drain(&rx);
        assert_eq!(
            ev1,
            vec![
                DaemonEvent::LongStart(SideButton::Back),
                DaemonEvent::LongEnd(SideButton::Back)
            ]
        );
        // limiar de 500 ms: 400 ms no avançar vira curto
        h.set_threshold_ms(500);
        std::thread::sleep(Duration::from_millis(30));
        fake.button(BTN_EXTRA, 1);
        std::thread::sleep(Duration::from_millis(400));
        fake.button(BTN_EXTRA, 0);
        std::thread::sleep(Duration::from_millis(80));
        assert!(drain(&rx).is_empty(), "sem LongStart com limiar 500");
        // gestos desligados: o press do voltar sai na hora
        h.set_enabled(false);
        std::thread::sleep(Duration::from_millis(30));
        fake.button(BTN_SIDE, 1);
        std::thread::sleep(Duration::from_millis(600));
        fake.button(BTN_SIDE, 0);
        std::thread::sleep(Duration::from_millis(80));
        h.set_enabled(true);
        assert!(drain(&rx).is_empty(), "pausado não gera gesto");
        // só o avançar desligado: segurar 600 ms não gera gesto e o press sai na hora
        h.set_long_press(SideButton::Forward, false);
        std::thread::sleep(Duration::from_millis(30));
        fake.button(BTN_EXTRA, 1);
        std::thread::sleep(Duration::from_millis(600));
        fake.button(BTN_EXTRA, 0);
        std::thread::sleep(Duration::from_millis(80));
        h.set_long_press(SideButton::Forward, true);
        assert!(drain(&rx).is_empty(), "botão desligado não gera gesto");
        // movimento
        for i in 0..200 {
            fake.frame(&[Ev::new(EV_REL, REL_X, if i % 2 == 0 { 1 } else { -1 })]);
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(80));

        let evs = ver.finish();
        assert_eq!(
            keys(&evs, BTN_SIDE),
            vec![1, 0, 1, 0],
            "curto repassado; longo engolido; pausado repassado"
        );
        assert_eq!(
            keys(&evs, BTN_EXTRA),
            vec![1, 0, 1, 0],
            "400 ms < 500 ms = curto; desligado repassado"
        );
        let extra: Vec<&Ev> = evs
            .iter()
            .filter(|e| e.kind == EV_KEY && e.code == BTN_EXTRA)
            .collect();
        assert!(
            extra[3].time_us() - extra[2].time_us() >= 500_000,
            "desligado: press saiu antes do release físico"
        );
        let rel = evs
            .iter()
            .filter(|e| e.kind == EV_REL && e.code == REL_X)
            .count();
        assert_eq!(rel, 200, "movimento íntegro");
        // no modo pausado, o press saiu antes do release físico (>= 500 ms de diferença)
        let side: Vec<&Ev> = evs
            .iter()
            .filter(|e| e.kind == EV_KEY && e.code == BTN_SIDE)
            .collect();
        assert!(side[3].time_us() - side[2].time_us() >= 500_000);

        h.shutdown();
        assert!(!grabbed(&fake.node), "shutdown soltou o grab");
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn live_panic_mid_long_press_emits_long_end_then_error() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse p{}", std::process::id());
        let (fake, h, rx, _clone) = start(&name);
        fake.button(BTN_SIDE, 1);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(DaemonEvent::LongStart(SideButton::Back))
        );
        h.shared.send(Cmd::Panic);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(DaemonEvent::LongEnd(SideButton::Back)),
            "LongEnd antes do erro"
        );
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(DaemonEvent::IntegrationError { message, .. }) if message.contains("panic")
        ));
        assert!(!grabbed(&fake.node), "unwind soltou o grab");
        fake.button(BTN_SIDE, 0);
        drop(h);
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn live_watchdog_covers_the_grab_boundary() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse b{}", std::process::id());
        let fake = Fake::new(&name);
        let (tx, rx) = channel();
        let mut o = opts(&name);
        o.stall_after_grab = Duration::from_millis(500);
        let h = InputHandle::spawn_with(o, tx, false).expect("spawn");
        // travado logo depois do EVIOCGRAB, antes do laço: o watchdog solta mesmo assim
        let ev = rx.recv_timeout(Duration::from_secs(3));
        assert!(
            matches!(&ev, Ok(DaemonEvent::IntegrationError { message, .. }) if message.contains("watchdog")),
            "{ev:?}"
        );
        assert!(!grabbed(&fake.node), "grab solto durante o travamento");
        drop(h);
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn live_click_right_after_grab_is_not_lost() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse c{}", std::process::id());
        let fake = Fake::new(&name);
        let (tx, _rx) = channel();
        let mut o = opts(&name);
        o.stall_after_grab = Duration::from_millis(150);
        let h = InputHandle::spawn_with(o, tx, false).expect("spawn");
        let mut clone = None;
        assert!(wait_until(Duration::from_secs(3), || {
            clone = lock(&h.shared.clone_node).clone();
            clone.is_some()
        }));
        let ver = Verifier::new(&clone.unwrap()); // aberto durante o settle de 300 ms
        assert!(wait_until(Duration::from_secs(3), || engaged(&h)));
        // dentro da janela entre o grab e a leitura da fronteira
        fake.button(BTN_LEFT, 1);
        fake.button(BTN_LEFT, 0);
        fake.frame(&[Ev::new(EV_REL, REL_X, 1)]);
        std::thread::sleep(Duration::from_millis(400));
        let evs = ver.finish();
        assert_eq!(
            keys(&evs, BTN_LEFT),
            vec![1, 0],
            "clique pós-grab chegou ao clone"
        );
        assert_eq!(
            evs.iter().filter(|e| e.kind == EV_REL).count(),
            1,
            "movimento pós-grab chegou uma vez"
        );
        h.shutdown();
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um dispositivo falso"]
    fn live_opened_keyboard_is_refused_before_any_grab() {
        crate::gamepad::check_fixture_guard(None).expect("proteção das fixtures de entrada");
        let name = format!("{FIXTURE_PREFIX}Teste teclado k{}", std::process::id());
        let mut caps = fake_caps(&name);
        caps.keys.push(30); // KEY_A
        let dev = Uinput::create_fixture(&caps).expect("uinput");
        let node = dev.event_node().expect("nó do falso");
        assert!(wait_until(Duration::from_secs(3), || sys::open_evdev(
            &node, false
        )
        .is_ok()));
        let error = open_mouse(&node, &opts(&name)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
        assert!(error.to_string().contains("TypingKeys"), "{error}");
        assert!(!grabbed(&node));
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn live_ebusy_waits_without_retry_loop() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse e{}", std::process::id());
        let fake = Fake::new(&name);
        // outro "processo" segura o grab do falso
        let other = sys::open_evdev(&fake.node, false).unwrap();
        sys::grab(other.as_raw_fd(), true).unwrap();
        let (tx, rx) = channel();
        let h = InputHandle::spawn_with(opts(&name), tx, false).expect("spawn");
        let ev = rx.recv_timeout(Duration::from_secs(3));
        assert!(
            matches!(&ev, Ok(DaemonEvent::IntegrationError { message, .. }) if message.contains("EBUSY")),
            "{ev:?}"
        );
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(
            h.shared.acquires.load(Ordering::SeqCst),
            1,
            "o inotify do próprio clone não dispara novas tentativas"
        );
        assert!(rx.try_recv().is_err(), "sem erros repetidos");
        drop(other);
        drop(h);
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn live_shutdown_never_blocks_on_a_stuck_thread() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse s{}", std::process::id());
        let (fake, h, _rx, _clone) = start(&name);
        h.shared.send(Cmd::Stall(Duration::from_secs(4)));
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        h.shutdown();
        let took = t.elapsed();
        assert!(
            took < Duration::from_millis(1600),
            "shutdown levou {took:?}"
        );
        assert!(!grabbed(&fake.node), "grab solto");
        // a thread abandonada acorda depois e encerra sozinha
        std::thread::sleep(Duration::from_secs(4));
    }

    #[test]
    #[ignore = "ao vivo: precisa de /dev/uinput; usa só um mouse falso"]
    fn live_watchdog_and_hotplug() {
        let name = format!("{FIXTURE_PREFIX}Teste mouse w{}", std::process::id());
        let (fake, h, rx, _clone) = start(&name);

        // laço travado por 400 ms: o watchdog solta o grab e avisa
        h.shared.send(Cmd::Stall(Duration::from_millis(400)));
        let t0 = Instant::now();
        assert!(
            wait_until(Duration::from_millis(390), || !grabbed(&fake.node)),
            "grab solto durante o travamento"
        );
        let released_ms = t0.elapsed().as_millis();
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(DaemonEvent::IntegrationError {
                source: "input",
                ..
            })
        ));
        // depois do backoff, agarra de novo
        assert!(wait_engaged(&h), "reagarrou após o backoff");
        eprintln!("watchdog soltou o grab {released_ms} ms após o início do travamento");

        // hotplug: o mouse some → erro; volta → agarra de novo
        let old = fake.node.clone();
        drop(fake);
        let ev = rx.recv_timeout(Duration::from_secs(2));
        assert!(
            matches!(&ev, Ok(DaemonEvent::IntegrationError { message, .. }) if message.contains("desconectado")),
            "{ev:?}"
        );
        let fake2 = Fake::new(&name);
        assert!(
            wait_engaged(&h),
            "hotplug: reagarrou {} (antes {})",
            fake2.node.display(),
            old.display()
        );
        assert!(grabbed(&fake2.node), "o grab é real no kernel");
        drop(h);
        assert!(!grabbed(&fake2.node), "Drop soltou o grab");
    }
}
