//! SIGINT/SIGTERM entregues como chamada numa thread própria, para o daemon encerrar limpo
//! (soltar o grab, apagar o socket) em vez de morrer pela ação padrão.
//!
//! Sem polling: os sinais ficam bloqueados em todas as threads e uma thread dedicada dorme em
//! `sigwait(3)` até um deles chegar.

use std::io;
use std::thread::JoinHandle;

fn termination_set() -> libc::sigset_t {
    // SAFETY: `sigset_t` é POD; zerado e depois inicializado por `sigemptyset`.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: `set` é um sigset_t válido e gravável; SIGINT/SIGTERM são sinais válidos.
    unsafe {
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
    }
    set
}

/// Bloqueia SIGINT e SIGTERM na thread atual e chama `on_signal(número)` a cada um que chegar.
///
/// Chame no início do `main`, **antes** de criar qualquer outra thread: as threads herdam a
/// máscara, e uma thread criada antes receberia o sinal pela ação padrão (encerrar o processo).
pub fn forward_termination(on_signal: impl Fn(i32) + Send + 'static) -> io::Result<JoinHandle<()>> {
    let set = termination_set();
    // SAFETY: `set` é válido; o último argumento nulo dispensa a máscara anterior.
    let r = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r));
    }
    std::thread::Builder::new()
        .name("toolbox-signals".into())
        .spawn(move || {
            loop {
                let mut sig: libc::c_int = 0;
                // SAFETY: `set` e `sig` são válidos durante a chamada.
                let r = unsafe { libc::sigwait(&set, &mut sig) };
                if r == 0 {
                    on_signal(sig);
                } else {
                    tracing::error!(errno = r, "sigwait falhou; sinais sem tratamento");
                    return;
                }
            }
        })
}

// Sem teste unitário: no executor de testes, as outras threads não bloqueiam o sinal e um
// SIGTERM ao processo poderia encerrá-lo. Validado ao vivo com `kill -TERM` no `toolboxd`
// (ver `apps/toolboxd/src/main.rs`).
