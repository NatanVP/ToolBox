//! Captura ao vivo dos botões laterais do mouse REAL, por pouco tempo, para validação manual.
//!
//! ```text
//! timeout 40 cargo run -p toolbox-linux --example input_live -- --duration 15 [--threshold-ms 250] [--device /dev/input/by-id/...]
//! ```
//!
//! Imprime `LongStart`/`LongEnd` e erros de integração. Cliques curtos chegam ao desktop como
//! voltar/avançar normais. A duração tem teto de 30 s; ao fim, o `shutdown` solta o grab.
//! Ctrl+C/SIGTERM encerram o processo e o kernel solta o grab ao fechar o fd.

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use toolbox_core::config::InputConfig;
use toolbox_linux::gamepad::check_fixture_guard;
use toolbox_linux::input::InputHandle;

const MAX_DURATION_S: u64 = 30;

fn usage() -> ! {
    eprintln!(
        "uso: input_live [--duration S (padrão 10, máx {MAX_DURATION_S})] [--threshold-ms N] [--device CAMINHO]"
    );
    std::process::exit(2)
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "toolbox_linux=debug".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let mut cfg = InputConfig::default();
    let mut duration = Duration::from_secs(10);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = || args.next().unwrap_or_else(|| usage());
        match a.as_str() {
            "--duration" => {
                let s: u64 = val().parse().unwrap_or_else(|_| usage());
                duration = Duration::from_secs(s.clamp(1, MAX_DURATION_S));
            }
            "--threshold-ms" => cfg.long_press_ms = val().parse().unwrap_or_else(|_| usage()),
            "--device" => cfg.device = Some(val()),
            _ => usage(),
        }
    }

    if let Err(error) = check_fixture_guard(None) {
        eprintln!("{error}");
        std::process::exit(1);
    }
    let (tx, rx) = channel();
    let handle = match InputHandle::spawn(&cfg, tx) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("ERRO: {e}");
            std::process::exit(1)
        }
    };
    eprintln!(
        "captura por {} s, limiar {} ms",
        duration.as_secs(),
        cfg.long_press_ms
    );
    let end = Instant::now() + duration;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(ev) => println!("{ev:?}"),
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    handle.shutdown();
    eprintln!("fim: grab solto");
}
