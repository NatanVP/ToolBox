//! Autoteste ao vivo da pílula de "processando" (máx. ~5 s).
//!
//! Mostra a pílula "Corrigindo…" por 3 s no centro de baixo da tela (sem escolha no menu, como o
//! ditado) e sai. Não abre o menu, não lê o mouse nem o teclado: a pílula tem região de entrada
//! vazia, os cliques passam por ela. Qualquer erro de integração do overlay encerra com falha.
//!
//! Uso: `timeout 10 cargo run -p toolbox-linux --example pill_live`
//! (com `RUST_LOG=debug` para ver "pílula aberta" e "pílula escondida").

use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use toolbox_core::DaemonEvent;
use toolbox_linux::overlay::OverlayHandle;

const SHOW: Duration = Duration::from_secs(3);

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("debug")),
        )
        .with_ansi(false)
        .init();
    let (tx, rx) = mpsc::channel();
    let overlay = match OverlayHandle::spawn(tx) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("overlay indisponível: {e}");
            return ExitCode::FAILURE;
        }
    };
    let pill = match overlay.pill() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pílula indisponível: {e}");
            return ExitCode::FAILURE;
        }
    };
    let guard = pill.begin("Corrigindo…", false);
    let end = Instant::now() + SHOW;
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(DaemonEvent::IntegrationError { source, message }) => {
                eprintln!("erro de integração ({source}): {message}");
                return ExitCode::FAILURE;
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => {
                eprintln!("canal de eventos encerrado");
                return ExitCode::FAILURE;
            }
        }
    }
    drop(guard);
    // Dá tempo de o overlay esconder a pílula antes de encerrar a thread.
    std::thread::sleep(Duration::from_millis(200));
    drop(overlay);
    if let Ok(DaemonEvent::IntegrationError { source, message }) = rx.try_recv() {
        eprintln!("erro de integração ({source}): {message}");
        return ExitCode::FAILURE;
    }
    println!(
        "pílula mostrada por {} s e escondida sem erro",
        SHOW.as_secs()
    );
    ExitCode::SUCCESS
}
