//! Autoteste ao vivo da leitura da seleção (Fase 3, Task 1), **só leitura** (máx. ~10 s).
//!
//! A cada 3 s (três rodadas) lê a seleção primária (PRIMARY) e salva uma cópia do clipboard
//! como o `replace_selection` faria antes de colar, e imprime só TAMANHOS, contagens e o idioma
//! detectado: nunca o texto. Não oferece nada, não manda atalho nenhum e não muda o clipboard.
//! Selecione um texto em qualquer app enquanto ele roda.
//!
//! Uso: `timeout 20 cargo run -p toolbox-linux --example selection_live`.
//!
//! A substituição (clipboard + Ctrl+V + restauração) é coberta pelos testes unitários com um
//! sistema falso (`selection::tests`); ao vivo, ela é validada pelo daemon no roteiro da Fase 3.

use std::time::{Duration, Instant};

use toolbox_core::rewrite::detect_language;
use toolbox_linux::selection::{SnapshotError, read_primary_text, snapshot_clipboard};

const ROUNDS: usize = 3;
const PAUSE: Duration = Duration::from_secs(3);
const MAX_RUN: Duration = Duration::from_secs(10);

fn main() {
    let started = Instant::now();
    for round in 1..=ROUNDS {
        if started.elapsed() > MAX_RUN {
            break;
        }
        let t = Instant::now();
        match read_primary_text() {
            Ok(Some(text)) => println!(
                "[{round}] PRIMARY: {} bytes, {} linhas, idioma {:?} ({} ms)",
                text.len(),
                text.lines().count(),
                detect_language(&text),
                t.elapsed().as_millis()
            ),
            Ok(None) => println!("[{round}] PRIMARY: vazia ou sem texto"),
            Err(e) => println!("[{round}] PRIMARY: erro {:?}", e.kind()),
        }
        let t = Instant::now();
        match snapshot_clipboard() {
            Ok(s) if s.is_empty() => println!("[{round}] CLIPBOARD: vazio"),
            Ok(s) => println!(
                "[{round}] CLIPBOARD salvo: {s:?}, texto: {} ({} ms)",
                if s.text().is_some() { "sim" } else { "não" },
                t.elapsed().as_millis()
            ),
            Err(SnapshotError::Secret) => println!("[{round}] CLIPBOARD: segredo (não lido)"),
            Err(e) => println!("[{round}] CLIPBOARD: {e}"),
        }
        if round < ROUNDS {
            std::thread::sleep(PAUSE);
        }
    }
}
