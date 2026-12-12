//! Spike 07 do ToolBox (descartável): EVIOCGRAB no mouse físico + clone uinput, com curto/longo
//! em BTN_SIDE (voltar) e BTN_EXTRA (avançar).
//!
//! Uso:
//!   input-grab --list
//!   input-grab [--device /dev/input/eventN] [--duration 20] [--threshold-ms 250] [--verify-clone]
//!   input-grab --probe /dev/input/eventN      (o nó está livre? grab+ungrab instantâneo)
//!   input-grab --selftest                     (circuito fechado com mouse falso; nada chega ao desktop)

mod device;
mod engine;
mod selftest;
mod sm;
mod sys;
mod translate;

use engine::{Config, Shared, percentile};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

const MAX_DURATION_S: u64 = 120;

fn usage() -> ! {
    eprintln!(
        "uso: input-grab [--device NÓ] [--duration S (padrão 20, máx {MAX_DURATION_S})] \
         [--threshold-ms N (250)] [--settle-ms N (300)] [--verify-clone] [--panic-after-ms N]\n     \
         input-grab --list | --probe NÓ | --selftest"
    );
    std::process::exit(2)
}

fn num(v: Option<String>) -> u64 {
    v.and_then(|s| s.parse().ok()).unwrap_or_else(|| usage())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut cfg = Config {
        device: PathBuf::new(),
        threshold_ms: 250,
        duration: Duration::from_secs(20),
        settle_ms: 300,
        allow_virtual: false,
        panic_after_ms: None,
        print: true,
    };
    let mut verify_clone = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--list" => return list(),
            "--selftest" => std::process::exit(selftest::run()),
            "--probe" => return probe(PathBuf::from(args.next().unwrap_or_else(|| usage()))),
            "--inject-motion" => {
                let node = PathBuf::from(args.next().unwrap_or_else(|| usage()));
                std::process::exit(inject_motion(&node, num(args.next())))
            }
            "--device" => cfg.device = PathBuf::from(args.next().unwrap_or_else(|| usage())),
            "--duration" => {
                cfg.duration = Duration::from_secs(num(args.next()).min(MAX_DURATION_S))
            }
            "--threshold-ms" => cfg.threshold_ms = num(args.next()),
            "--settle-ms" => cfg.settle_ms = num(args.next()),
            "--panic-after-ms" => cfg.panic_after_ms = Some(num(args.next())),
            "--verify-clone" => verify_clone = true,
            _ => usage(),
        }
    }
    if cfg.device.as_os_str().is_empty() {
        let found: Vec<_> = device::scan()
            .into_iter()
            .filter(|c| c.verdict == device::Verdict::Ok)
            .collect();
        match found.as_slice() {
            [one] => cfg.device = one.node.clone(),
            [] => {
                eprintln!("nenhum mouse elegível (veja --list)");
                std::process::exit(1)
            }
            _ => {
                eprintln!("mais de um mouse elegível; escolha com --device (veja --list)");
                std::process::exit(1)
            }
        }
    }
    std::process::exit(real_run(cfg, verify_clone));
}

fn list() {
    for c in device::scan() {
        println!("{}  {:?}  \"{}\"", c.node.display(), c.verdict, c.name);
    }
}

fn probe(node: PathBuf) {
    let f = match sys::open_evdev(&node, false) {
        Ok(f) => f,
        Err(e) => {
            println!("PROBE {}: não abre ({e})", node.display());
            std::process::exit(1)
        }
    };
    use std::os::fd::AsRawFd;
    match sys::grab(f.as_raw_fd(), true) {
        Ok(()) => {
            let _ = sys::grab(f.as_raw_fd(), false);
            println!("PROBE {}: LIVRE (ninguém segura EVIOCGRAB)", node.display());
        }
        Err(e) => {
            println!("PROBE {}: OCUPADO ({e})", node.display());
            std::process::exit(1)
        }
    }
}

/// Medição sem o usuário mexer no mouse: escreve `frames` quadros de movimento ±1 (soma zero) no
/// nó do mouse físico, a ~1 kHz. Só roda se o nó estiver agarrado por outro processo (o spike):
/// com `EVIOCGRAB` ativo, o kernel entrega eventos escritos no nó apenas ao dono do grab
/// (`input_inject_event` só passa quando `dev->grab` é o handle do evdev), então eles percorrem
/// o caminho real nó → spike → clone → compositor. Sem grab, recusa (iriam direto ao compositor).
fn inject_motion(node: &std::path::Path, frames: u64) -> i32 {
    use std::os::fd::AsRawFd;
    let f = match sys::open_evdev(node, true) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("não abre {} para escrita: {e}", node.display());
            return 1;
        }
    };
    if sys::grab(f.as_raw_fd(), true).is_ok() {
        let _ = sys::grab(f.as_raw_fd(), false);
        eprintln!(
            "RECUSADO: {} não está agarrado; nada injetado",
            node.display()
        );
        return 1;
    }
    let t0 = sys::now_us();
    for i in 0..frames {
        let dx = if i % 2 == 0 { 1 } else { -1 };
        let evs = [sys::Ev::new(sys::EV_REL, sys::REL_X, dx), sys::Ev::syn()];
        if let Err(e) = sys::write_events(f.as_raw_fd(), &evs) {
            eprintln!("write: {e}");
            return 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    eprintln!(
        "injetados {frames} quadros (±1, soma 0) em {:.2} s",
        (sys::now_us() - t0) as f64 / 1e6
    );
    0
}

/// Bloqueia SIGINT/SIGTERM e devolve um signalfd para o `poll` do loop.
fn signal_fd() -> i32 {
    // SAFETY: sigset local; a máscara é aplicada antes de criar threads (elas herdam).
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        libc::signalfd(-1, &set, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC)
    }
}

fn real_run(cfg: Config, verify_clone: bool) -> i32 {
    let sig = signal_fd();
    let shared = Arc::new(Shared::default());

    // Watchdog independente do loop: se o loop travar, solta o grab e encerra o processo.
    {
        let shared = shared.clone();
        let limit = cfg.duration + Duration::from_secs(cfg.settle_ms / 1000 + 7);
        std::thread::spawn(move || {
            std::thread::sleep(limit);
            let fd = shared.src_fd.load(Ordering::SeqCst);
            if fd > 0 {
                let _ = sys::grab(fd, false);
            }
            eprintln!("WATCHDOG: loop não terminou a tempo; grab solto, saindo");
            std::process::exit(3);
        });
    }

    let stop_verify = Arc::new(AtomicBool::new(false));
    let clone_events = Arc::new(AtomicU64::new(0));
    let mut verifier = None;
    eprintln!(
        "input-grab: {} | limiar {} ms | duração {} s",
        cfg.device.display(),
        cfg.threshold_ms,
        cfg.duration.as_secs()
    );
    let t0 = sys::now_us();
    let result = engine::run(&cfg, None, Some(sig), &shared, |ready| {
        eprintln!(
            "GRAB ativo em \"{}\" (+{} ms); clone = {}",
            ready.source_name,
            (sys::now_us() - t0) / 1000,
            ready.clone_node.display()
        );
        if verify_clone {
            let (node, stop, count) = (
                ready.clone_node.clone(),
                stop_verify.clone(),
                clone_events.clone(),
            );
            verifier = Some(std::thread::spawn(move || {
                count_clone_events(node, stop, count)
            }));
        }
    });
    stop_verify.store(true, Ordering::SeqCst);
    if let Some(v) = verifier {
        let _ = v.join();
    }
    let stats = match result {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ERRO: {e}");
            return 1;
        }
    };
    let (rss, hwm) = sys::rss_kib();
    let lat = &stats.rel_lat_us;
    println!("--- resumo ---");
    println!(
        "dispositivo: {} ({})",
        cfg.device.display(),
        stats.source_name
    );
    println!("saída: {}", stats.exit_reason);
    println!("espera p/ grab (botões soltos): {} ms", stats.grab_wait_ms);
    println!(
        "eventos: entrada {} | saída no clone {} | SYN_DROPPED {} | resyncs {}",
        stats.events_in, stats.events_out, stats.syn_dropped, stats.resyncs
    );
    if verify_clone {
        println!(
            "verificação: leitor do clone (sem grab) recebeu {} eventos",
            clone_events.load(Ordering::SeqCst)
        );
    }
    println!(
        "latência repasse de movimento (ts evdev → após write no clone), µs: n={} p50={} p99={} max={}",
        lat.len(),
        percentile(lat, 50.0),
        percentile(lat, 99.0),
        lat.iter().max().copied().unwrap_or(0)
    );
    println!(
        "atraso do disparo do longo além do limiar, µs: n={} p50={} max={}",
        stats.long_fire_late_us.len(),
        percentile(&stats.long_fire_late_us, 50.0),
        stats.long_fire_late_us.iter().max().copied().unwrap_or(0)
    );
    println!(
        "CPU do loop: {:.1} ms em {:.1} s ({:.3}% de um núcleo) | acordadas do poll: {}",
        stats.loop_cpu_us as f64 / 1000.0,
        stats.loop_wall_us as f64 / 1e6,
        stats.loop_cpu_us as f64 / stats.loop_wall_us.max(1) as f64 * 100.0,
        stats.wakeups
    );
    println!("memória: VmRSS {rss} KiB | VmHWM {hwm} KiB");
    let clicks = stats
        .notes
        .iter()
        .filter(|(_, n)| matches!(n, sm::Output::Click { .. }))
        .count();
    let longs = stats
        .notes
        .iter()
        .filter(|(_, n)| matches!(n, sm::Output::LongStart { .. }))
        .count();
    println!("gestos: curtos {clicks} | longos {longs}");
    0
}

/// Lê o clone sem grab (o compositor continua recebendo) e conta eventos: prova de entrega.
/// Este leitor usa timeout de 200 ms só para checar a parada (thread de verificação, não o loop).
fn count_clone_events(node: PathBuf, stop: Arc<AtomicBool>, count: Arc<AtomicU64>) {
    use std::os::fd::AsRawFd;
    let mut f = None;
    for _ in 0..100 {
        if let Ok(x) = sys::open_evdev(&node, false) {
            f = Some(x);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let Some(f) = f else {
        eprintln!("verificação: não abriu {}", node.display());
        return;
    };
    let mut buf = [sys::Ev::default(); 64];
    while !stop.load(Ordering::SeqCst) {
        let mut p = libc::pollfd {
            fd: f.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: um pollfd válido.
        if unsafe { libc::poll(&mut p, 1, 200) } > 0 {
            if p.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                break;
            }
            while let Ok(n) = sys::read_events(f.as_raw_fd(), &mut buf) {
                if n == 0 {
                    break;
                }
                count.fetch_add(n as u64, Ordering::SeqCst);
            }
        }
    }
}
