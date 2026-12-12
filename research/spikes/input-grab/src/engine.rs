//! O loop: mouse físico (com `EVIOCGRAB`) → `Translator` → clone uinput.
//!
//! Ordem de segurança: (1) cria o clone; (2) espera `settle_ms` para o compositor abrir o clone;
//! (3) espera nenhum botão estar pressionado; (4) grab; (5) descarta o que já estava no buffer
//! (o compositor já recebeu). Saída: `GrabGuard` solta o grab e `Uinput` destrói o clone no `Drop`,
//! inclusive num panic. Sem polling: o `poll` só tem timeout curto enquanto um botão lateral está
//! pendente; fora isso o único timeout é o fim de `--duration` (uma acordada).

use crate::sm::Output;
use crate::sys::{self, EV_REL, EV_SYN, Ev, GrabGuard, SYN_DROPPED, SYN_REPORT, Uinput};
use crate::translate::Translator;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::time::Duration;

pub struct Config {
    pub device: PathBuf,
    pub threshold_ms: u64,
    pub duration: Duration,
    pub settle_ms: u64,
    /// Só o autoteste: permite capturar uma fonte virtual (o mouse falso do teste).
    pub allow_virtual: bool,
    pub panic_after_ms: Option<u64>,
    pub print: bool,
}

#[derive(Default)]
pub struct Shared {
    pub src_fd: AtomicI32,
    pub tid: AtomicI32,
    pub wakeups: AtomicU64,
}

pub struct Ready {
    pub clone_node: PathBuf,
    pub source_name: String,
}

#[derive(Default, Debug)]
pub struct Stats {
    pub source_name: String,
    pub rel_lat_us: Vec<u32>,
    pub long_fire_late_us: Vec<u32>,
    pub events_in: u64,
    pub events_out: u64,
    pub syn_dropped: u64,
    pub resyncs: u64,
    pub wakeups: u64,
    pub loop_cpu_us: u64,
    pub loop_wall_us: u64,
    pub grab_wait_ms: u64,
    pub notes: Vec<(u64, Output)>,
    pub exit_reason: String,
}

fn ms(us: u64) -> f64 {
    us as f64 / 1000.0
}

fn print_note(n: &Output) {
    let line = match n {
        Output::Click { button, held_us } => format!(
            "SHORT {} held={:.1}ms -> press+release no clone",
            button.name(),
            ms(*held_us)
        ),
        Output::LongStart { button, held_us } => {
            format!("LONG_START {} held={:.1}ms", button.name(), ms(*held_us))
        }
        Output::LongEnd { button, held_us } => {
            format!("LONG_END {} held={:.1}ms", button.name(), ms(*held_us))
        }
    };
    let mut so = io::stdout().lock();
    let _ = writeln!(so, "{line}");
    let _ = so.flush();
}

pub fn run(
    cfg: &Config,
    control: Option<RawFd>,
    signal: Option<RawFd>,
    shared: &Shared,
    on_ready: impl FnOnce(&Ready),
) -> io::Result<Stats> {
    if !cfg.allow_virtual && crate::device::is_virtual(&cfg.device) {
        return Err(io::Error::other(format!(
            "{} é um dispositivo virtual: recusado (nunca capturar o próprio clone)",
            cfg.device.display()
        )));
    }
    // SAFETY: gettid não tem pré-condições.
    shared
        .tid
        .store(unsafe { libc::gettid() }, Ordering::SeqCst);
    let src = sys::open_evdev(&cfg.device, false)?;
    let sfd = src.as_raw_fd();
    sys::set_monotonic_clock(sfd)?;
    let caps = sys::Caps::read(sfd)?;
    let mut stats = Stats {
        source_name: caps.name.clone(),
        ..Stats::default()
    };

    // (1) clone antes de qualquer grab; (2) assentar
    let clone = Uinput::create(&caps)?;
    let clone_node = clone.event_node()?;
    std::thread::sleep(Duration::from_millis(cfg.settle_ms));

    // (3)+(4) grab só com todos os botões soltos
    let t_wait = sys::now_us();
    let any_held = || sys::keys_held(sfd).map(|k| k.iter().any(|&b| b != 0));
    let guard = loop {
        if sys::now_us() - t_wait > 5_000_000 {
            return Err(io::Error::other(
                "botão pressionado por mais de 5 s: grab abortado",
            ));
        }
        if any_held()? {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let g = GrabGuard::take(sfd)?;
        if any_held()? {
            drop(g);
            continue;
        }
        break g;
    };
    stats.grab_wait_ms = (sys::now_us() - t_wait) / 1000;
    shared.src_fd.store(sfd, Ordering::SeqCst);
    // (5) o que estava no buffer antes do grab já foi entregue ao compositor
    let mut buf = [Ev::default(); 64];
    while sys::read_events(sfd, &mut buf)? > 0 {}

    on_ready(&Ready {
        clone_node,
        source_name: caps.name.clone(),
    });

    let mut tr = Translator::new(cfg.threshold_ms * 1000);
    let (mut out, mut notes) = (Vec::<Ev>::with_capacity(256), Vec::<Output>::new());
    let start = sys::now_us();
    let cpu0 = sys::thread_cpu_us();
    let deadline = start + cfg.duration.as_micros() as u64;
    let panic_at = cfg.panic_after_ms.map(|p| start + p * 1000);
    let mut paused = false;

    'main: loop {
        let now = sys::now_us();
        if now >= deadline {
            stats.exit_reason = "duração atingida".into();
            break;
        }
        if panic_at.is_some_and(|p| now >= p) {
            panic!("panic de teste (--panic-after-ms)");
        }
        let mut wake = deadline;
        if let Some(p) = panic_at {
            wake = wake.min(p);
        }
        if let Some(d) = tr.sm.next_deadline() {
            wake = wake.min(d);
        }
        let timeout_ms = wake.saturating_sub(now).div_ceil(1000).min(i32::MAX as u64) as i32;

        let mut fds = Vec::with_capacity(3);
        if !paused {
            fds.push(libc::pollfd {
                fd: sfd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        for fd in [control, signal].into_iter().flatten() {
            fds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        // SAFETY: `fds` é um array válido de pollfd.
        let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout_ms) };
        stats.wakeups += 1;
        shared.wakeups.fetch_add(1, Ordering::Relaxed);
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        for p in &fds {
            if p.revents == 0 {
                continue;
            }
            if p.fd == sfd {
                if p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    stats.exit_reason = "mouse desconectado".into();
                    break 'main;
                }
                loop {
                    let n = sys::read_events(sfd, &mut buf)?;
                    if n == 0 {
                        break;
                    }
                    stats.events_in += n as u64;
                    for ev in &buf[..n] {
                        if ev.kind == EV_SYN && ev.code == SYN_DROPPED {
                            stats.syn_dropped += 1;
                        }
                        if tr.feed(*ev, &mut out, &mut notes) {
                            stats.resyncs += 1;
                            let held = sys::keys_held(sfd)?;
                            tr.resync(&held, sys::now_us(), &mut out, &mut notes);
                        }
                    }
                }
            } else if Some(p.fd) == control {
                let mut b = [0u8; 1];
                // SAFETY: lê 1 byte para `b`.
                if unsafe { libc::read(p.fd, b.as_mut_ptr().cast(), 1) } == 1 {
                    match b[0] {
                        b'P' => paused = true,
                        b'R' => paused = false,
                        _ => {
                            stats.exit_reason = "parada pelo controle".into();
                            break 'main;
                        }
                    }
                }
            } else if Some(p.fd) == signal {
                let mut si = [0u8; 128]; // struct signalfd_siginfo
                // SAFETY: lê no máximo 128 bytes para `si`.
                unsafe { libc::read(p.fd, si.as_mut_ptr().cast(), si.len()) };
                let signo = u32::from_ne_bytes([si[0], si[1], si[2], si[3]]);
                stats.exit_reason = format!("sinal {signo}");
                break 'main;
            }
        }
        tr.tick(sys::now_us(), &mut notes);

        if !out.is_empty() {
            sys::write_events(clone.fd(), &out)?;
            let t = sys::now_us();
            stats.events_out += out.len() as u64;
            // latência por quadro com movimento: timestamp evdev de entrada → depois do write
            let mut in_frame_rel = false;
            for e in &out {
                if e.kind == EV_REL && !in_frame_rel {
                    in_frame_rel = true;
                    stats
                        .rel_lat_us
                        .push(t.saturating_sub(e.time_us()).min(u32::MAX as u64) as u32);
                }
                if e.kind == EV_SYN && e.code == SYN_REPORT {
                    in_frame_rel = false;
                }
            }
            out.clear();
        }
        for n in notes.drain(..) {
            if let Output::LongStart { held_us, .. } = n {
                stats
                    .long_fire_late_us
                    .push(held_us.saturating_sub(cfg.threshold_ms * 1000) as u32);
            }
            if cfg.print {
                print_note(&n);
            }
            stats.notes.push((sys::now_us(), n));
        }
    }

    let now = sys::now_us();
    tr.shutdown(now, &mut notes);
    for n in notes.drain(..) {
        if cfg.print {
            print_note(&n);
        }
        stats.notes.push((now, n));
    }
    stats.loop_cpu_us = sys::thread_cpu_us() - cpu0;
    stats.loop_wall_us = now - start;
    shared.src_fd.store(-1, Ordering::SeqCst);
    drop(guard); // ungrab antes de destruir o clone
    drop(clone);
    Ok(stats)
}

pub fn percentile(v: &[u32], p: f64) -> u32 {
    if v.is_empty() {
        return 0;
    }
    let mut s = v.to_vec();
    s.sort_unstable();
    let i = ((p / 100.0) * (s.len() - 1) as f64).round() as usize;
    s[i.min(s.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn percentile_basics() {
        let v: Vec<u32> = (1..=100).collect();
        assert_eq!(percentile(&v, 50.0), 51);
        assert_eq!(percentile(&v, 99.0), 99);
        assert_eq!(percentile(&[], 50.0), 0);
    }
}
