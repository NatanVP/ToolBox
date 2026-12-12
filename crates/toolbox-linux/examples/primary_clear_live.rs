//! Autoteste ao vivo do esvaziamento da PRIMARY (máx. ~5 s). Imprime só TAMANHOS.
//!
//! Depois de uma substituição, as ferramentas de texto esvaziam a PRIMARY
//! (`ClipboardMonitor::clear_primary`) para a próxima ação não reler o texto antigo. Este
//! exemplo lê a PRIMARY, pede ao compositor que a esvazie e lê de novo: a segunda leitura deve
//! sair vazia. O CLIPBOARD não é tocado. Selecione um texto em qualquer app antes de rodar (a
//! seleção visível pode continuar marcada; só a PRIMARY some, até a próxima seleção).
//!
//! Uso: `timeout 20 cargo run -p toolbox-linux --example primary_clear_live`.

use std::sync::mpsc;
use std::time::Duration;

use toolbox_linux::clipboard::ClipboardMonitor;
use toolbox_linux::selection::read_primary_text;

fn describe(label: &str) -> bool {
    match read_primary_text() {
        Ok(Some(text)) => {
            println!("{label}: PRIMARY com {} bytes", text.len());
            true
        }
        Ok(None) => {
            println!("{label}: PRIMARY vazia ou sem texto");
            false
        }
        Err(e) => {
            println!("{label}: PRIMARY ilegível ({:?})", e.kind());
            false
        }
    }
}

fn main() {
    let (tx, _rx) = mpsc::channel();
    let monitor = match ClipboardMonitor::spawn(tx) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("monitor de clipboard indisponível: {e}");
            std::process::exit(2);
        }
    };
    let had = describe("antes");
    if let Err(e) = monitor.clear_primary(Duration::from_secs(2)) {
        eprintln!("clear_primary falhou: {:?}", e.kind());
        std::process::exit(1);
    }
    let still = describe("depois");
    match (had, still) {
        (_, true) => {
            println!("FALHOU: a PRIMARY continua com texto");
            std::process::exit(1);
        }
        (true, false) => println!("OK: a PRIMARY foi esvaziada"),
        (false, false) => {
            println!("INCONCLUSIVO: não havia PRIMARY; selecione um texto e rode de novo")
        }
    }
}
