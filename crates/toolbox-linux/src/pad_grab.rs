//! Captura exclusiva do controle para o menu radial e para o modo mouse.
//!
//! Enquanto a captura estiver ativa, o jogo que lê evdev deixa de receber o controle. Ao
//! encerrar a captura, o ToolBox solta o grab e **devolve o
//! estado real**: o kernel não manda nada ao soltar, então o jogo ficaria com o gatilho
//! apertado e o analógico onde estava. A análise (o que o grab bloqueia, o que não bloqueia e a
//! injeção pelo próprio nó) está em `docs/research/2026-12-09-grab-controle.md`.
//!
//! Partes: a lógica pura (decisão de grab, o que injetar, o eco), testada sem hardware; a E/S
//! ([`pad_grab_acquire`], [`pad_grab_ungrab`], [`pad_grab_restore`]); e o watchdog ([`PadWatchdog`]), que solta o
//! grab à força se o laço travar.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use toolbox_core::DaemonEvent;

use crate::gamepad::is_gamepad_bits;
use crate::pad_mouse::PadMouseOut;
use crate::sys::{self, EV_ABS, EV_KEY, EV_REL, EventFd, KEY_CNT, test_bit};
use toolbox_core::pad_mouse::MouseOut;

/// Laço ocupado por mais que isto com o grab ativo = travado: o watchdog solta o grab. É o
/// mesmo prazo da captura do mouse (`input.rs`).
const STALL_LIMIT: Duration = Duration::from_millis(250);
/// Idade máxima de um grab para o watchdog: o prazo de segurança do menu (`MAX_OPEN`, 120 s)
/// mais uma folga. Só cobre um despertar perdido; o laço normalmente solta bem antes.
const MAX_GRAB: Duration = Duration::from_secs(125);
/// Quanto tempo o eco da nossa própria injeção ainda é reconhecido.
const ECHO_TTL: Duration = Duration::from_millis(250);
/// Eixos acima disto são multitoque (`ABS_MT_*`): nunca fazem parte de um controle.
const ABS_LIMIT: u16 = 0x2f;

// ============================================================================== lógica pura

/// O que fazer com o grab depois de uma volta do laço.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrabAction {
    Nothing,
    Acquire,
    Release,
}

/// O grab existe com o modo mouse ou com o menu do controle aberto e `block_game` ligado. Um único ponto
/// decide: todo caminho que fecha o menu (item, cancelamento, `B`, `Abort`, prazo, desconexão)
/// deixa o gesto inativo, e a próxima volta do laço solta.
///
/// `blocked` = não agarrar de novo neste gesto: já se tentou (todos recusaram, `EBUSY`) ou o
/// watchdog soltou à força. Só vale até o gesto ficar inativo, e nunca impede de soltar.
pub fn pad_grab_action(grab_requested: bool, grabbed: bool, blocked: bool) -> GrabAction {
    match (grab_requested, grabbed) {
        (true, false) if blocked => GrabAction::Nothing,
        (true, false) => GrabAction::Acquire,
        (false, true) => GrabAction::Release,
        _ => GrabAction::Nothing,
    }
}

/// Estado de um eixo: valor, faixa e `fuzz` do kernel (o filtro que o kernel aplica a um evento
/// injetado, ver [`pad_grab_resync`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsState {
    pub code: u16,
    pub value: i32,
    pub min: i32,
    pub max: i32,
    pub fuzz: i32,
}

/// O que um controle mostra num instante: botões apertados e eixos.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub keys: Vec<u16>,
    pub abs: Vec<AbsState>,
}

/// Eventos que fazem um leitor que viu `seen` passar a ver `now` (ver a seção 5 da análise).
///
/// O kernel ignora um evento injetado que não muda o estado **real** do dispositivo, e o estado
/// real já é `now`. Por isso:
/// - botão apertado em `seen` e solto em `now`: aperto e soltura (o leitor já o tinha apertado,
///   então só a soltura é nova para ele);
/// - botão apertado só durante o grab: nada (a soltura real chega depois e é inofensiva; o `A`
///   que confirmou o menu não vira um aperto no jogo);
/// - eixo que mudou: primeiro o valor que o leitor **já tem** (`seen`) e, no mesmo quadro, o real.
///   O kernel só deixa passar o que muda o estado dele (que já é o real), então o `seen` abre a
///   porta e o leitor vê **uma** mudança, de `seen` para o real, sem extremo nem pico. O kernel
///   também aplica o `fuzz` do eixo ao evento injetado: diferença até `fuzz` é imperceptível e
///   não se corrige; entre `fuzz` e `2 * fuzz` o kernel suavizaria o valor (erraria o final),
///   e só nessa faixa estreita passa-se por um extremo, que está longe de tudo.
///
/// Devolve vazio quando nada mudou; senão termina com `SYN_REPORT`.
pub fn pad_grab_resync(seen: &Snapshot, now: &Snapshot) -> Vec<sys::Ev> {
    let mut out = Vec::new();
    for &code in &seen.keys {
        if !now.keys.contains(&code) {
            out.push(sys::Ev::new(EV_KEY, code, 1));
            out.push(sys::Ev::new(EV_KEY, code, 0));
        }
    }
    for old in &seen.abs {
        let Some(cur) = now.abs.iter().find(|a| a.code == old.code) else {
            continue;
        };
        let diff = (cur.value - old.value).abs();
        if diff <= cur.fuzz {
            continue;
        }
        let door = if diff > cur.fuzz.saturating_mul(2) {
            old.value
        } else if cur.value - cur.min >= cur.max - cur.value {
            cur.min
        } else {
            cur.max
        };
        out.push(sys::Ev::new(EV_ABS, cur.code, door));
        out.push(sys::Ev::new(EV_ABS, cur.code, cur.value));
    }
    if !out.is_empty() {
        out.push(sys::Ev::syn());
    }
    out
}

/// O ToolBox também lê o nó em que injetou: sem isto, o aperto injetado do gatilho começaria o
/// gesto de novo. Guarda o que foi escrito e engole o eco, na mesma ordem e por pouco tempo.
#[derive(Debug, Default)]
pub struct Echo {
    expected: VecDeque<(u16, u16, i32)>,
    until: Option<Instant>,
}

impl Echo {
    /// Registra o que vai ser escrito (só botões e eixos; o `SYN` não conta).
    pub fn expect(&mut self, events: &[sys::Ev], now: Instant) {
        self.expected = events
            .iter()
            .filter(|e| e.kind == EV_KEY || e.kind == EV_ABS)
            .map(|e| (e.kind, e.code, e.value))
            .collect();
        self.until = Some(now + ECHO_TTL);
    }

    /// Esquece o eco pendente (a injeção falhou).
    pub fn clear(&mut self) {
        self.expected.clear();
        self.until = None;
    }

    /// `true` se `ev` é o próximo eco esperado (e então deve ser ignorado).
    pub fn swallow(&mut self, ev: &sys::Ev, now: Instant) -> bool {
        if self.until.is_none_or(|t| now >= t) {
            self.expected.clear();
            self.until = None;
            return false;
        }
        if self.expected.front() == Some(&(ev.kind, ev.code, ev.value)) {
            self.expected.pop_front();
            return true;
        }
        false
    }

    /// Há eco pendente (só os testes olham).
    #[cfg(test)]
    pub fn is_pending(&self) -> bool {
        !self.expected.is_empty()
    }
}

// ====================================================================================== E/S

/// Lê o que o controle mostra agora: botões apertados (`EVIOCGKEY`) e os eixos que ele tem.
pub fn pad_grab_snapshot(fd: RawFd) -> io::Result<Snapshot> {
    let held = sys::keys_held(fd)?;
    let keys = (0..KEY_CNT)
        .filter(|&c| test_bit(&held, c))
        .filter_map(|c| u16::try_from(c).ok())
        .collect();
    let mut present = [0u8; 8];
    sys::bits(fd, EV_ABS, &mut present)?;
    let mut abs = Vec::new();
    for code in 0..ABS_LIMIT {
        if test_bit(&present, usize::from(code))
            && let Ok(info) = sys::abs_info(fd, code)
        {
            abs.push(AbsState {
                code,
                value: info.value,
                min: info.minimum,
                max: info.maximum,
                fuzz: info.fuzz,
            });
        }
    }
    Ok(Snapshot { keys, abs })
}

/// Faz o grab de `file` e devolve o que o jogo viu até aqui. O estado é lido **antes** do
/// grab: o que mudar na fração de tempo entre os dois chega ao jogo e é corrigido na soltura
/// só se ainda diferir.
///
/// Erro (`EBUSY` quando outro processo, como o Steam, já tem o nó) = seguir sem grab nesse nó.
pub fn pad_grab_acquire(file: &File) -> io::Result<Snapshot> {
    let seen = pad_grab_snapshot(file.as_raw_fd())?;
    sys::grab(file.as_raw_fd(), true)?;
    Ok(seen)
}

/// Solta o grab de `file`. O erro **não** pode ser ignorado: um grab que não saiu prenderia o
/// controle (quem chama reabre o nó, e fechar o descritor antigo solta o grab).
pub fn pad_grab_ungrab(file: &File) -> io::Result<()> {
    loop {
        match sys::grab(file.as_raw_fd(), false) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

/// Depois de soltar o grab de `file`, devolve ao jogo o estado real: injeta pelo próprio nó o que
/// [`pad_grab_resync`] manda. O nó é reaberto para escrita por `/proc/self/fd/<fd>`, que mira
/// o **mesmo** dispositivo que o descritor já aberto (dois controles iguais não se confundem
/// pelo `eventN`). Falhar em injetar nunca desfaz a soltura: o pior caso é um botão preso até o
/// jogador apertá-lo de novo (melhor que o controle preso). Devolve quantos eventos foram
/// injetados.
pub fn pad_grab_restore(
    file: &File,
    seen: &Snapshot,
    echo: &mut Echo,
    verify: impl Fn(RawFd) -> bool,
) -> usize {
    let fd = file.as_raw_fd();
    let Ok(now) = pad_grab_snapshot(fd) else {
        return 0;
    };
    let events = pad_grab_resync(seen, &now);
    if events.is_empty() {
        return 0;
    }
    let reopen = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(format!("/proc/self/fd/{fd}"));
    let Ok(writer) = reopen else {
        tracing::debug!("controle sem permissão de escrita: estado não devolvido ao jogo");
        return 0;
    };
    // Só escreve num controle (a mesma regra da leitura).
    if !verify(writer.as_raw_fd()) {
        return 0;
    }
    echo.expect(&events, Instant::now());
    match sys::write_events(writer.as_raw_fd(), &events) {
        Ok(()) => events.len(),
        Err(e) => {
            // Nada foi (ou só parte foi) escrito: não há eco a esperar, e engolir um aperto real
            // do mesmo botão seria pior.
            echo.clear();
            tracing::debug!(erro = %e, "injeção do estado do controle falhou");
            0
        }
    }
}

// ================================================================================= watchdog

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Estado salvo do controle. O watchdog pode soltar e corrigir o mesmo nó sem depender do laço.
#[derive(Debug)]
pub(crate) struct PadGrab {
    file: Arc<File>,
    seen: Snapshot,
    echo: Arc<Mutex<Echo>>,
}

impl PadGrab {
    pub(crate) fn acquire(file: Arc<File>, echo: Arc<Mutex<Echo>>) -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            seen: pad_grab_acquire(&file)?,
            file,
            echo,
        }))
    }

    pub(crate) fn release(&self) -> io::Result<()> {
        pad_grab_ungrab(&self.file)?;
        pad_grab_restore(&self.file, &self.seen, &mut lock(&self.echo), |fd| {
            let (mut key, mut rel, mut abs) = ([0u8; sys::KEY_BYTES], [0u8; 8], [0u8; 8]);
            sys::bits(fd, EV_KEY, &mut key).is_ok()
                && sys::bits(fd, EV_REL, &mut rel).is_ok()
                && sys::bits(fd, EV_ABS, &mut abs).is_ok()
                && is_gamepad_bits(&key, &rel, &abs)
        });
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn test_grab(file: Arc<File>) -> Arc<Self> {
        Arc::new(Self {
            file,
            seen: Snapshot::default(),
            echo: Arc::default(),
        })
    }
}

#[derive(Default)]
struct WdState {
    grabs: Vec<Arc<PadGrab>>,
    mouse: Option<PadMouseOut>,
    /// O modo mouse não tem tempo máximo, mas segue sujeito ao prazo de travamento.
    persistent: bool,
    since: Option<Instant>,
    busy_since: Option<Instant>,
    fired: bool,
    stop: bool,
}

/// Solta o mouse virtual e os grabs mesmo quando o laço do controle está travado.
#[derive(Default)]
pub(crate) struct PadWatchdog {
    st: Mutex<WdState>,
    cv: Condvar,
    wake: Option<Arc<EventFd>>,
}

impl std::fmt::Debug for PadWatchdog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PadWatchdog").finish_non_exhaustive()
    }
}

impl PadWatchdog {
    pub(crate) fn new(wake: Arc<EventFd>) -> Self {
        Self {
            wake: Some(wake),
            ..Self::default()
        }
    }

    /// Publica os nós antes de usar a saída ou fechar um descritor. Se o watchdog já disparou,
    /// o laço precisa tratar o aviso antes de registrar outro grab.
    pub(crate) fn set_grabbed(&self, grabs: Vec<Arc<PadGrab>>, persistent: bool) -> bool {
        let mut s = lock(&self.st);
        if s.fired {
            return false;
        }
        if s.persistent == persistent
            && s.grabs.len() == grabs.len()
            && s.grabs
                .iter()
                .zip(&grabs)
                .all(|(old, new)| Arc::ptr_eq(old, new))
        {
            return true;
        }
        if grabs.is_empty() {
            s.since = None;
            s.busy_since = None;
        } else if s.grabs.is_empty() {
            let now = Instant::now();
            s.since = Some(now);
            s.busy_since = Some(now);
        } else if persistent != s.persistent {
            s.since = Some(Instant::now());
        }
        s.persistent = persistent;
        s.grabs = grabs;
        self.cv.notify_one();
        true
    }

    pub(crate) fn release_grabs(&self) -> Vec<RawFd> {
        let mut s = lock(&self.st);
        let mut failed = Vec::new();
        for grab in s.grabs.drain(..) {
            if let Err(error) = grab.release()
                && error.raw_os_error() != Some(libc::ENODEV)
            {
                tracing::warn!(erro = %error, "falha ao soltar controle; fechando o descritor");
                failed.push(grab.file.as_raw_fd());
            }
        }
        s.since = None;
        s.busy_since = None;
        self.cv.notify_one();
        failed
    }

    pub(crate) fn install_mouse(&self, out: PadMouseOut) -> bool {
        let mut s = lock(&self.st);
        if s.grabs.is_empty() || s.fired {
            return false;
        }
        s.mouse = Some(out);
        true
    }

    pub(crate) fn has_mouse(&self) -> bool {
        lock(&self.st).mouse.is_some()
    }

    pub(crate) fn emit_mouse(&self, out: MouseOut) -> io::Result<()> {
        if let Some(mouse) = &mut lock(&self.st).mouse {
            mouse.emit(out)?;
        }
        Ok(())
    }

    pub(crate) fn destroy_mouse(&self) {
        drop(lock(&self.st).mouse.take());
    }

    pub(crate) fn busy(&self) {
        let mut s = lock(&self.st);
        if !s.grabs.is_empty() {
            s.busy_since = Some(Instant::now());
            self.cv.notify_one();
        }
    }

    /// Um passo sabidamente lento (criar o dispositivo uinput) ganha `extra` além do prazo normal.
    /// Se o passo travar de verdade, o watchdog ainda dispara depois dele.
    pub(crate) fn allow_slow(&self, extra: Duration) {
        let mut s = lock(&self.st);
        if !s.grabs.is_empty() {
            s.busy_since = Some(Instant::now() + extra);
            self.cv.notify_one();
        }
    }

    pub(crate) fn idle(&self) {
        if lock(&self.st).busy_since.take().is_some() {
            self.cv.notify_one();
        }
    }

    pub(crate) fn take_fired(&self) -> bool {
        std::mem::take(&mut lock(&self.st).fired)
    }

    pub(crate) fn stop(&self) {
        lock(&self.st).stop = true;
        self.cv.notify_one();
    }

    pub(crate) fn run(&self, tx: &Sender<DaemonEvent>) {
        let mut s = lock(&self.st);
        loop {
            if s.stop {
                return;
            }
            let stall = s.busy_since.map(|t| t + STALL_LIMIT);
            let age = s.since.filter(|_| !s.persistent).map(|t| t + MAX_GRAB);
            let Some(deadline) = stall.into_iter().chain(age).min() else {
                s = self
                    .cv
                    .wait(s)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                continue;
            };
            let now = Instant::now();
            if now >= deadline {
                // A saída deixa de existir primeiro, inclusive com botão ou modificador retido.
                drop(s.mouse.take());
                for grab in s.grabs.drain(..) {
                    let _ = grab.release();
                }
                s.since = None;
                s.busy_since = None;
                s.fired = true;
                if let Some(wake) = &self.wake {
                    wake.wake();
                }
                tracing::error!("watchdog soltou o controle e a saída virtual");
                let _ = tx.send(DaemonEvent::IntegrationError {
                    source: "gamepad",
                    message: "watchdog soltou o controle e a saída virtual".into(),
                });
                continue;
            }
            s = self
                .cv
                .wait_timeout(s, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

// ================================================================================ testes

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::{BTN_EAST, BTN_SELECT, BTN_SOUTH, PadGesture, PadInput, PadSettings};
    use toolbox_core::PadEvent;

    const AXIS_X: u16 = 0;
    const HAT_X: u16 = 0x10;

    fn abs(code: u16, value: i32) -> AbsState {
        AbsState {
            code,
            value,
            min: -32768,
            max: 32767,
            fuzz: 16,
        }
    }

    fn snap(keys: &[u16], axes: &[(u16, i32)]) -> Snapshot {
        Snapshot {
            keys: keys.to_vec(),
            abs: axes.iter().map(|&(c, v)| abs(c, v)).collect(),
        }
    }

    // ------------------------------------------------------------ decisão: quando há grab

    #[test]
    fn grab_follows_the_request_even_when_blocked() {
        use GrabAction::*;
        assert_eq!(pad_grab_action(true, false, false), Acquire);
        assert_eq!(pad_grab_action(true, true, false), Nothing);
        assert_eq!(pad_grab_action(false, true, false), Release);
        assert_eq!(pad_grab_action(false, false, false), Nothing);
        assert_eq!(pad_grab_action(true, false, true), Nothing);
        assert_eq!(pad_grab_action(false, true, true), Release);
    }

    const HOLD: Duration = Duration::from_millis(250);
    const SETTINGS: PadSettings = PadSettings {
        trigger: BTN_SELECT,
        hold: HOLD,
        deadzone: 0.35,
        switcher: None,
    };

    fn key(code: u16, down: bool) -> PadInput {
        PadInput::Key { code, down }
    }

    /// Gesto com o menu aberto pelo dispositivo 1.
    fn opened() -> (PadGesture, Instant) {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        assert!(g.feed(1, key(BTN_SELECT, true), t0).is_empty());
        let t1 = t0 + HOLD;
        assert_eq!(g.tick(t1)[0], PadEvent::Open);
        (g, t1)
    }

    fn action(g: &PadGesture, grabbed: bool) -> GrabAction {
        pad_grab_action(g.is_active(), grabbed, false)
    }

    #[test]
    fn a_short_tap_or_a_press_never_grabs() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        assert_eq!(action(&g, false), GrabAction::Nothing);
        g.feed(1, key(BTN_SELECT, true), t0);
        assert_eq!(action(&g, false), GrabAction::Nothing, "ainda segurando");
        g.feed(1, key(BTN_SELECT, false), t0 + Duration::from_millis(100));
        assert_eq!(action(&g, false), GrabAction::Nothing, "toque curto");
    }

    #[test]
    fn opening_the_menu_grabs() {
        let (g, _) = opened();
        assert_eq!(action(&g, false), GrabAction::Acquire);
        assert_eq!(action(&g, true), GrabAction::Nothing);
    }

    #[test]
    fn every_way_of_closing_the_menu_releases() {
        // Item/gaveta fechada pelo daemon (`menu_closed`: item, cancelamento, qualquer desfecho).
        let (mut g, _) = opened();
        g.menu_closed();
        assert_eq!(action(&g, true), GrabAction::Release, "menu_closed");

        // `B` com o menu aberto só *pede* o cancelamento; quem fecha é o `menu_closed` depois.
        let (mut g, t) = opened();
        let ev = g.feed(1, key(BTN_EAST, true), t);
        assert_eq!(ev, vec![PadEvent::Cancel]);
        assert_eq!(action(&g, true), GrabAction::Nothing, "ainda aberto");
        g.menu_closed();
        assert_eq!(action(&g, true), GrabAction::Release, "B → fechou");

        // `A` idem (ativa o item e o daemon fecha o menu).
        let (mut g, t) = opened();
        assert_eq!(g.feed(1, key(BTN_SOUTH, true), t), vec![PadEvent::Confirm]);
        g.menu_closed();
        assert_eq!(action(&g, true), GrabAction::Release, "A → fechou");

        // Prazo de segurança.
        let (mut g, t) = opened();
        assert_eq!(
            g.tick(t + Duration::from_secs(121)),
            vec![PadEvent::Abort],
            "prazo"
        );
        assert_eq!(action(&g, true), GrabAction::Release, "prazo");

        // Desconexão do dono do gesto.
        let (mut g, _) = opened();
        assert_eq!(g.device_removed(1), vec![PadEvent::Abort]);
        assert_eq!(action(&g, true), GrabAction::Release, "desconexão");
    }

    #[test]
    fn the_grab_stays_while_a_drawer_keeps_the_menu_open() {
        // Soltar o gatilho num item que deixa o menu aberto (gaveta): segue com grab.
        let (mut g, t) = opened();
        assert_eq!(
            g.feed(1, key(BTN_SELECT, false), t + Duration::from_millis(50)),
            vec![PadEvent::Release]
        );
        assert_eq!(action(&g, true), GrabAction::Nothing);
        g.menu_closed();
        assert_eq!(action(&g, true), GrabAction::Release);
    }

    // ---------------------------------------------------- o que devolver ao jogo depois

    #[test]
    fn nothing_changed_nothing_to_inject() {
        let s = snap(&[BTN_SELECT], &[(AXIS_X, 0)]);
        assert!(pad_grab_resync(&s, &s).is_empty());
    }

    #[test]
    fn a_released_trigger_is_sent_as_press_then_release() {
        let seen = snap(&[BTN_SELECT], &[]);
        let now = snap(&[], &[]);
        assert_eq!(
            pad_grab_resync(&seen, &now),
            vec![
                sys::Ev::new(EV_KEY, BTN_SELECT, 1),
                sys::Ev::new(EV_KEY, BTN_SELECT, 0),
                sys::Ev::syn()
            ]
        );
    }

    #[test]
    fn a_button_held_through_the_whole_grab_is_left_alone() {
        let s = snap(&[BTN_SELECT], &[]);
        assert!(pad_grab_resync(&s, &s).is_empty());
    }

    #[test]
    fn a_button_pressed_only_during_the_grab_is_not_leaked() {
        // `A` confirmou o menu e segue apertado: o jogo não pode receber esse aperto.
        let seen = snap(&[], &[]);
        let now = snap(&[BTN_SOUTH], &[]);
        assert!(pad_grab_resync(&seen, &now).is_empty());
    }

    #[test]
    fn a_moved_axis_goes_through_the_value_the_reader_already_has() {
        // Estava em 5000 quando o grab começou e voltou a 0: o jogo vê uma só mudança, 5000→0,
        // sem passar por extremo nenhum.
        let seen = snap(&[], &[(AXIS_X, 5000)]);
        let now = snap(&[], &[(AXIS_X, 0)]);
        assert_eq!(
            pad_grab_resync(&seen, &now),
            vec![
                sys::Ev::new(EV_ABS, AXIS_X, 5000),
                sys::Ev::new(EV_ABS, AXIS_X, 0),
                sys::Ev::syn()
            ]
        );
    }

    #[test]
    fn a_stick_pushed_during_the_menu_never_spikes_to_full_travel() {
        let seen = snap(&[], &[(AXIS_X, 0)]);
        let now = snap(&[], &[(AXIS_X, 30000)]);
        let evs = pad_grab_resync(&seen, &now);
        assert!(
            evs.iter()
                .all(|e| e.kind == sys::EV_SYN || e.value == 0 || e.value == 30000)
        );
    }

    #[test]
    fn a_difference_within_the_fuzz_is_not_corrected() {
        let seen = snap(&[], &[(AXIS_X, 100)]);
        assert!(pad_grab_resync(&seen, &snap(&[], &[(AXIS_X, 110)])).is_empty());
        assert!(pad_grab_resync(&seen, &snap(&[], &[(AXIS_X, 116)])).is_empty());
    }

    #[test]
    fn between_fuzz_and_twice_the_fuzz_the_door_is_the_far_end_of_the_range() {
        // O kernel suavizaria um valor entre `fuzz` e `2 * fuzz`: ali (e só ali) usa-se o extremo
        // mais distante do valor real como "porta".
        let seen = snap(&[], &[(AXIS_X, 0)]);
        let high = snap(&[], &[(AXIS_X, 25)]);
        assert_eq!(pad_grab_resync(&seen, &high)[0].value, -32768);
        assert_eq!(pad_grab_resync(&seen, &high)[1].value, 25);
        let low = snap(&[], &[(AXIS_X, -25)]);
        assert_eq!(pad_grab_resync(&seen, &low)[0].value, 32767);
    }

    #[test]
    fn dpad_axis_without_fuzz_goes_through_the_seen_value() {
        // D-pad: faixa -1..1, sem fuzz. Visto = 1, real = 0: 1 e depois 0.
        let hat = |value| Snapshot {
            keys: vec![],
            abs: vec![AbsState {
                code: HAT_X,
                value,
                min: -1,
                max: 1,
                fuzz: 0,
            }],
        };
        assert_eq!(
            pad_grab_resync(&hat(1), &hat(0)),
            vec![
                sys::Ev::new(EV_ABS, HAT_X, 1),
                sys::Ev::new(EV_ABS, HAT_X, 0),
                sys::Ev::syn()
            ]
        );
    }

    #[test]
    fn an_unchanged_axis_is_not_touched() {
        let s = snap(&[], &[(AXIS_X, 123), (1, -5)]);
        let now = snap(&[], &[(AXIS_X, 123), (1, 900)]);
        let evs = pad_grab_resync(&s, &now);
        assert!(evs.iter().all(|e| e.kind != EV_ABS || e.code == 1));
    }

    // -------------------------------------------------------------------------------- eco

    #[test]
    fn the_echo_of_our_own_injection_is_swallowed_in_order() {
        let t = Instant::now();
        let evs = pad_grab_resync(&snap(&[BTN_SELECT], &[]), &snap(&[], &[]));
        let mut echo = Echo::default();
        echo.expect(&evs, t);
        for e in &evs {
            if e.kind == sys::EV_SYN {
                continue;
            }
            assert!(echo.swallow(e, t), "{e:?}");
        }
        assert!(!echo.is_pending());
        // Um aperto real depois do eco não é engolido.
        assert!(!echo.swallow(&sys::Ev::new(EV_KEY, BTN_SELECT, 1), t));
    }

    #[test]
    fn a_real_event_between_echoes_is_not_swallowed() {
        let t = Instant::now();
        let mut echo = Echo::default();
        echo.expect(
            &[
                sys::Ev::new(EV_KEY, BTN_SELECT, 1),
                sys::Ev::new(EV_KEY, BTN_SELECT, 0),
            ],
            t,
        );
        assert!(!echo.swallow(&sys::Ev::new(EV_ABS, AXIS_X, 77), t));
        assert!(echo.swallow(&sys::Ev::new(EV_KEY, BTN_SELECT, 1), t));
    }

    #[test]
    fn a_failed_injection_leaves_no_echo_behind() {
        let t = Instant::now();
        let mut echo = Echo::default();
        echo.expect(&[sys::Ev::new(EV_KEY, BTN_SELECT, 1)], t);
        echo.clear();
        assert!(!echo.is_pending());
        // Um aperto real do mesmo botão logo depois não é engolido.
        assert!(!echo.swallow(&sys::Ev::new(EV_KEY, BTN_SELECT, 1), t));
    }

    #[test]
    fn a_stale_echo_expires() {
        let t = Instant::now();
        let mut echo = Echo::default();
        echo.expect(&[sys::Ev::new(EV_KEY, BTN_SELECT, 1)], t);
        assert!(!echo.swallow(
            &sys::Ev::new(EV_KEY, BTN_SELECT, 1),
            t + ECHO_TTL + Duration::from_millis(1)
        ));
        assert!(!echo.is_pending());
    }

    // ---------------------------------------------------------------------------- watchdog

    fn test_grab() -> Arc<PadGrab> {
        PadGrab::test_grab(Arc::new(File::open("/dev/null").unwrap()))
    }

    #[test]
    fn the_watchdog_forgets_released_descriptors_and_only_fires_with_a_grab() {
        let wd = PadWatchdog::default();
        assert!(!wd.take_fired());
        wd.set_grabbed(vec![test_grab()], false);
        wd.set_grabbed(vec![], false);
        // Sem grab, o laço ocupado não dispara nada.
        wd.busy();
        assert!(!wd.take_fired());
    }

    #[test]
    fn the_watchdog_releases_a_stalled_loop() {
        let wd = std::sync::Arc::new(PadWatchdog::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let h = {
            let wd = wd.clone();
            std::thread::spawn(move || wd.run(&tx))
        };
        wd.set_grabbed(vec![test_grab()], false);
        let ev = rx.recv_timeout(Duration::from_secs(3)).ok();
        assert!(matches!(ev, Some(DaemonEvent::IntegrationError { .. })));
        assert!(wd.take_fired());
        wd.stop();
        let _ = h.join();
    }

    #[test]
    fn a_declared_slow_step_gets_extra_time_but_is_still_covered() {
        let wd = std::sync::Arc::new(PadWatchdog::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let h = {
            let wd = wd.clone();
            std::thread::spawn(move || wd.run(&tx))
        };
        wd.set_grabbed(vec![test_grab()], true);
        wd.allow_slow(Duration::from_millis(600));
        // Passa do prazo normal (250 ms) sem disparar...
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        // ...mas um passo que de fato trava continua sendo solto.
        let ev = rx.recv_timeout(Duration::from_secs(3)).ok();
        assert!(matches!(ev, Some(DaemonEvent::IntegrationError { .. })));
        wd.stop();
        let _ = h.join();
    }

    #[test]
    fn a_loop_that_keeps_sleeping_in_poll_is_not_a_stall() {
        let wd = std::sync::Arc::new(PadWatchdog::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let h = {
            let wd = wd.clone();
            std::thread::spawn(move || wd.run(&tx))
        };
        wd.set_grabbed(vec![test_grab()], false);
        wd.idle(); // o laço foi dormir no `poll` (o menu aberto espera o usuário)
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        assert!(!wd.take_fired());
        wd.stop();
        let _ = h.join();
    }
}
