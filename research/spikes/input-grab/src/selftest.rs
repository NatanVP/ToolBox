//! Autoteste em circuito fechado, sem tocar no mouse do usuário e sem nada chegar ao desktop:
//!
//!   injetor → mouse FALSO (uinput) --EVIOCGRAB pelo engine--> engine → clone --EVIOCGRAB pelo
//!   verificador--> verificador
//!
//! Os dois dispositivos virtuais aparecem para o KWin, mas ambos estão agarrados antes do primeiro
//! evento injetado, então o compositor não recebe nenhum evento deles.

use crate::engine::{self, Config, Shared, percentile};
use crate::sm::{Button, Output};
use crate::sys::{
    self, BTN_EXTRA, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SIDE, Caps, EV_KEY, EV_MSC, EV_REL,
    EV_SYN, Ev, MSC_SCAN, REL_HWHEEL, REL_HWHEEL_HI_RES, REL_WHEEL, REL_WHEEL_HI_RES, REL_X, REL_Y,
    SYN_REPORT, Uinput,
};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const MS: u64 = 1000;

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn open_retry(node: &Path) -> std::fs::File {
    for _ in 0..300 {
        if let Ok(f) = sys::open_evdev(node, false) {
            return f;
        }
        sleep_ms(10);
    }
    panic!("não abriu {} (ACL do udev?)", node.display());
}

struct Injector<'a>(&'a Uinput);

impl Injector<'_> {
    fn frame(&self, evs: &[Ev]) -> u64 {
        let mut v = evs.to_vec();
        v.push(Ev::syn());
        let t = sys::now_us();
        sys::write_events(self.0.fd(), &v).expect("write no mouse falso");
        t
    }
    fn button(&self, code: u16, value: i32) -> u64 {
        // como um mouse real: MSC_SCAN + EV_KEY no mesmo quadro
        self.frame(&[
            Ev::new(EV_MSC, MSC_SCAN, 0x90000 + i32::from(code - BTN_LEFT) + 1),
            Ev::new(EV_KEY, code, value),
        ])
    }
    fn motion(&self) -> u64 {
        self.frame(&[Ev::new(EV_REL, REL_X, 1), Ev::new(EV_REL, REL_Y, -1)])
    }
}

struct Check {
    fails: u32,
}

impl Check {
    fn ok(&mut self, cond: bool, what: &str) {
        println!("{} {what}", if cond { "PASS" } else { "FAIL" });
        if !cond {
            self.fails += 1;
        }
    }
}

fn presses(evs: &[Ev], code: u16, from: u64, to: u64) -> Vec<(i32, u64)> {
    evs.iter()
        .filter(|e| e.kind == EV_KEY && e.code == code && (from..=to).contains(&e.time_us()))
        .map(|e| (e.value, e.time_us()))
        .collect()
}

fn sum(evs: &[Ev], code: u16, to: u64) -> i64 {
    evs.iter()
        .filter(|e| e.kind == EV_REL && e.code == code && e.time_us() <= to)
        .map(|e| i64::from(e.value))
        .sum()
}

fn note_at(notes: &[(u64, Output)], want: fn(&Output) -> bool, from: u64) -> Option<(u64, Output)> {
    notes.iter().find(|(t, n)| *t >= from && want(n)).copied()
}

pub fn run() -> i32 {
    let mut c = Check { fails: 0 };
    let fake = Uinput::create(&Caps::fake_mouse("toolbox-spike fake mouse")).expect("uinput");
    let fake_node = fake.event_node().expect("nó do falso");
    drop(open_retry(&fake_node)); // espera a ACL do udev
    println!("mouse falso: {}", fake_node.display());

    let mut ctl = [0i32; 2];
    // SAFETY: `ctl` recebe dois fds.
    assert_eq!(unsafe { libc::pipe2(ctl.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    let send = |b: u8| {
        // SAFETY: escreve 1 byte no pipe de controle.
        unsafe { libc::write(ctl[1], [b].as_ptr().cast(), 1) };
    };

    let shared = Arc::new(Shared::default());
    let (tx, rx) = mpsc::channel();
    let eng = {
        let shared = shared.clone();
        let cfg = Config {
            device: fake_node.clone(),
            threshold_ms: 250,
            duration: Duration::from_secs(60),
            settle_ms: 300,
            allow_virtual: true,
            panic_after_ms: None,
            print: true,
        };
        let ctl_r = ctl[0];
        std::thread::spawn(move || {
            engine::run(&cfg, Some(ctl_r), None, &shared, |r| {
                let _ = tx.send(r.clone_node.clone());
            })
        })
    };
    let clone_node = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("engine pronto");
    println!("clone: {}", clone_node.display());

    // verificador: agarra o clone antes de qualquer injeção
    let vf = open_retry(&clone_node);
    sys::set_monotonic_clock(vf.as_raw_fd()).unwrap();
    sys::grab(vf.as_raw_fd(), true).expect("grab do clone");
    let stop = Arc::new(AtomicBool::new(false));
    let ver = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let mut buf = [Ev::default(); 256];
            while !stop.load(Ordering::SeqCst) {
                let mut p = libc::pollfd {
                    fd: vf.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: um pollfd válido; timeout só para checar a parada (thread de teste).
                if unsafe { libc::poll(&mut p, 1, 50) } > 0 {
                    while let Ok(n) = sys::read_events(vf.as_raw_fd(), &mut buf) {
                        if n == 0 {
                            break;
                        }
                        all.extend_from_slice(&buf[..n]);
                    }
                }
            }
            let _ = sys::grab(vf.as_raw_fd(), false);
            all
        })
    };
    let inj = Injector(&fake);

    // A. movimento a ~1 kHz
    let mut motion_t = Vec::new();
    for _ in 0..2000 {
        motion_t.push(inj.motion());
        sleep_ms(1);
    }
    // B. rodas hi-res
    for _ in 0..10 {
        inj.frame(&[
            Ev::new(EV_REL, REL_WHEEL, 1),
            Ev::new(EV_REL, REL_WHEEL_HI_RES, 120),
        ]);
        inj.frame(&[
            Ev::new(EV_REL, REL_HWHEEL, -1),
            Ev::new(EV_REL, REL_HWHEEL_HI_RES, -120),
        ]);
        sleep_ms(2);
    }
    // C. esquerdo/direito/meio
    for b in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
        inj.button(b, 1);
        sleep_ms(20);
        inj.button(b, 0);
        sleep_ms(20);
    }
    sleep_ms(50);
    // D. voltar curto (100 ms)
    let d_press = inj.button(BTN_SIDE, 1);
    sleep_ms(100);
    let d_rel = inj.button(BTN_SIDE, 0);
    sleep_ms(50);
    // E. voltar longo (400 ms)
    let e_press = inj.button(BTN_SIDE, 1);
    sleep_ms(400);
    let e_rel = inj.button(BTN_SIDE, 0);
    sleep_ms(50);
    // F. avançar curto (80 ms)
    let f_press = inj.button(BTN_EXTRA, 1);
    sleep_ms(80);
    let f_rel = inj.button(BTN_EXTRA, 0);
    sleep_ms(50);
    // G. avançar longo (600 ms) com movimento durante o hold
    let g_press = inj.button(BTN_EXTRA, 1);
    let mut g_motion_t = Vec::new();
    for _ in 0..50 {
        sleep_ms(10);
        g_motion_t.push(inj.motion());
    }
    sleep_ms(100);
    let g_rel = inj.button(BTN_EXTRA, 0);
    sleep_ms(50);
    // H. simultâneos: voltar curto dentro de um avançar longo
    let h0 = inj.button(BTN_SIDE, 1);
    sleep_ms(50);
    inj.button(BTN_EXTRA, 1);
    sleep_ms(70);
    let h_back_rel = inj.button(BTN_SIDE, 0);
    sleep_ms(330);
    let h_fwd_rel = inj.button(BTN_EXTRA, 0);
    sleep_ms(100);
    let before_drop = sys::now_us();

    // I. SYN_DROPPED: engine pausado, buffer do evdev transborda; voltar fica segurado no buraco
    send(b'P');
    sleep_ms(30);
    inj.button(BTN_LEFT, 1);
    for _ in 0..3000 {
        inj.motion();
    }
    inj.button(BTN_LEFT, 0);
    let i_press = inj.button(BTN_SIDE, 1);
    for _ in 0..3000 {
        inj.motion();
    }
    send(b'R');
    sleep_ms(450);
    let i_rel = inj.button(BTN_SIDE, 0);
    sleep_ms(100);

    // K. repouso: nenhuma acordada do engine em 3 s
    let w0 = shared.wakeups.load(Ordering::SeqCst);
    let tid = shared.tid.load(Ordering::SeqCst);
    let cpu = || -> u64 {
        let s = std::fs::read_to_string(format!("/proc/self/task/{tid}/stat")).unwrap_or_default();
        let f: Vec<&str> = s
            .rsplit(')')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        f.get(11).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0)
            + f.get(12).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0)
    };
    let c0 = cpu();
    sleep_ms(3000);
    let idle_wakeups = shared.wakeups.load(Ordering::SeqCst) - w0;
    let idle_ticks = cpu() - c0;

    stop.store(true, Ordering::SeqCst);
    let evs = ver.join().expect("verificador");
    send(b'S');
    let stats = eng.join().expect("engine").expect("engine ok");
    let (rss, hwm) = sys::rss_kib();

    // ---------------------------------------------------------------- verificações
    println!("--- verificações ---");
    let mx = 2000 + 50;
    c.ok(
        sum(&evs, REL_X, before_drop) == mx && sum(&evs, REL_Y, before_drop) == -mx,
        &format!(
            "A/G movimento: REL_X={} REL_Y={} (esperado {mx}/-{mx})",
            sum(&evs, REL_X, before_drop),
            sum(&evs, REL_Y, before_drop)
        ),
    );
    c.ok(
        sum(&evs, REL_WHEEL, u64::MAX) == 10
            && sum(&evs, REL_WHEEL_HI_RES, u64::MAX) == 1200
            && sum(&evs, REL_HWHEEL, u64::MAX) == -10
            && sum(&evs, REL_HWHEEL_HI_RES, u64::MAX) == -1200,
        "B rodas (inclusive hi-res) repassadas exatas",
    );
    for (b, n) in [
        (BTN_LEFT, "esquerdo"),
        (BTN_RIGHT, "direito"),
        (BTN_MIDDLE, "meio"),
    ] {
        let p = presses(&evs, b, 0, before_drop);
        c.ok(
            p.iter().map(|x| x.0).collect::<Vec<_>>() == [1, 0],
            &format!("C {n}: press+release repassados"),
        );
    }
    let d = presses(&evs, BTN_SIDE, d_press, d_rel + 50 * MS);
    c.ok(
        d.iter().map(|x| x.0).collect::<Vec<_>>() == [1, 0] && d.iter().all(|x| x.1 >= d_rel),
        &format!("D voltar curto: press+release no clone só depois do release físico ({d:?})"),
    );
    c.ok(
        presses(&evs, BTN_SIDE, e_press, e_rel + 50 * MS).is_empty(),
        "E voltar longo: BTN_SIDE nunca chega ao clone",
    );
    let e_ls = note_at(
        &stats.notes,
        |n| {
            matches!(
                n,
                Output::LongStart {
                    button: Button::Back,
                    ..
                }
            )
        },
        e_press,
    );
    let e_fire_ms = e_ls
        .map(|(t, _)| (t - e_press) as f64 / 1000.0)
        .unwrap_or(-1.0);
    c.ok(
        (250.0..280.0).contains(&e_fire_ms) && e_ls.is_some_and(|(t, _)| t < e_rel),
        &format!(
            "E LONG_START disparado pelo timer antes do release: {e_fire_ms:.1} ms após o press"
        ),
    );
    c.ok(
        note_at(
            &stats.notes,
            |n| {
                matches!(
                    n,
                    Output::LongEnd {
                        button: Button::Back,
                        ..
                    }
                )
            },
            e_rel,
        )
        .is_some(),
        "E LONG_END no release",
    );
    let f = presses(&evs, BTN_EXTRA, f_press, f_rel + 50 * MS);
    c.ok(
        f.iter().map(|x| x.0).collect::<Vec<_>>() == [1, 0],
        "F avançar curto: press+release no clone",
    );
    c.ok(
        presses(&evs, BTN_EXTRA, g_press, g_rel + 50 * MS).is_empty(),
        "G avançar longo: BTN_EXTRA nunca chega ao clone",
    );
    let g_seen = evs
        .iter()
        .filter(|e| e.kind == EV_REL && e.code == REL_X && (g_press..=g_rel).contains(&e.time_us()))
        .count();
    c.ok(
        g_seen == 50,
        &format!("G movimento durante o hold passa: {g_seen}/50 quadros"),
    );
    let h_back = presses(&evs, BTN_SIDE, h0, h_fwd_rel + 50 * MS);
    let h_fwd = presses(&evs, BTN_EXTRA, h0, h_fwd_rel + 50 * MS);
    c.ok(
        h_back.iter().map(|x| x.0).collect::<Vec<_>>() == [1, 0]
            && h_back.iter().all(|x| x.1 >= h_back_rel)
            && h_fwd.is_empty()
            && note_at(
                &stats.notes,
                |n| {
                    matches!(
                        n,
                        Output::LongStart {
                            button: Button::Forward,
                            ..
                        }
                    )
                },
                h0,
            )
            .is_some_and(|(t, _)| t < h_fwd_rel),
        "H simultâneos: voltar curto repassado, avançar longo engolido",
    );
    c.ok(
        stats.syn_dropped >= 1 && stats.resyncs >= 1,
        &format!(
            "I SYN_DROPPED visto ({}) e resync feito ({})",
            stats.syn_dropped, stats.resyncs
        ),
    );
    c.ok(
        presses(&evs, BTN_SIDE, i_press, i_rel + 50 * MS).is_empty()
            && note_at(
                &stats.notes,
                |n| {
                    matches!(
                        n,
                        Output::LongStart {
                            button: Button::Back,
                            ..
                        }
                    )
                },
                i_press,
            )
            .is_some(),
        "I voltar segurado através do SYN_DROPPED: resync → longo, nada no clone",
    );
    let mut down = std::collections::HashMap::new();
    for e in evs.iter().filter(|e| e.kind == EV_KEY) {
        down.insert(e.code, e.value);
    }
    c.ok(
        down.values().all(|&v| v == 0),
        "J nenhum botão preso no clone ao final",
    );
    let side_presses = evs
        .iter()
        .filter(|e| e.kind == EV_KEY && e.code == BTN_SIDE && e.value == 1)
        .count();
    let extra_presses = evs
        .iter()
        .filter(|e| e.kind == EV_KEY && e.code == BTN_EXTRA && e.value == 1)
        .count();
    c.ok(
        side_presses == 2 && extra_presses == 1,
        &format!("J só os curtos chegaram: BTN_SIDE {side_presses} (esperado 2), BTN_EXTRA {extra_presses} (esperado 1)"),
    );
    c.ok(
        idle_wakeups == 0,
        &format!("K repouso 3 s: {idle_wakeups} acordadas, {idle_ticks} ticks de CPU"),
    );
    c.ok(
        evs.iter()
            .all(|e| !(e.kind == EV_SYN && e.code != SYN_REPORT)),
        "clone nunca emite SYN_DROPPED/outros SYN",
    );

    // ---------------------------------------------------------------- números
    // timestamp no clone vs momento da injeção na fonte: o uinput copia o timestamp do evento
    // escrito (input_set_timestamp), então isto mede a PRESERVAÇÃO do timestamp, não latência.
    let recv: Vec<u64> = evs
        .iter()
        .filter(|e| e.kind == EV_REL && e.code == REL_X)
        .map(|e| e.time_us())
        .take(motion_t.len())
        .collect();
    let e2e: Vec<u32> = motion_t
        .iter()
        .zip(&recv)
        .map(|(a, b)| b.saturating_sub(*a) as u32)
        .collect();
    let lat = &stats.rel_lat_us;
    println!("--- números ---");
    println!(
        "latência engine (ts evdev da fonte → após write no clone), µs: n={} p50={} p99={} max={}",
        lat.len(),
        percentile(lat, 50.0),
        percentile(lat, 99.0),
        lat.iter().max().copied().unwrap_or(0)
    );
    println!(
        "ts do evento no clone − momento da injeção na fonte (uinput preserva o ts da fonte; NÃO é latência), µs: n={} p50={} p99={} max={}",
        e2e.len(),
        percentile(&e2e, 50.0),
        percentile(&e2e, 99.0),
        e2e.iter().max().copied().unwrap_or(0)
    );
    println!(
        "disparo do longo além do limiar, µs: {:?}",
        stats.long_fire_late_us
    );
    println!(
        "engine: eventos in {} out {} | acordadas {} | CPU {:.1} ms em {:.1} s | VmRSS {rss} KiB VmHWM {hwm} KiB (processo do autoteste)",
        stats.events_in,
        stats.events_out,
        stats.wakeups,
        stats.loop_cpu_us as f64 / 1000.0,
        stats.loop_wall_us as f64 / 1e6
    );
    let _ = g_motion_t;
    println!("RESULTADO: {} falha(s)", c.fails);
    i32::from(c.fails > 0)
}
