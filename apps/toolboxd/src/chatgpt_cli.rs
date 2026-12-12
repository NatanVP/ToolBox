//! `toolboxd chatgpt login [--reset]|status|logout`: Sign in with ChatGPT para o provedor
//! `kind = "chatgpt"`. Os tokens ficam só no Secret Service (KWallet); nada aqui imprime token.
//! Comandos interativos: podem mostrar o diálogo de desbloqueio da carteira.
//!
//! O login explica que o texto ditado vai para a OpenAI pela conta do usuário e pede um "sim"
//! explícito; o aceite fica no registro do Secret Service (nunca em arquivo) e o logout o apaga.

use std::io::BufRead;
use std::process::ExitCode;
use std::time::Duration;

use toolbox_linux::rewrite::chatgpt::{
    self, LoginOptions, LoginStatus, LogoutReport, oauth::Endpoints, store::SecretServiceStore,
};
use toolbox_linux::rewrite::secrets::SecretError;

/// Prazo para o usuário concluir o login no navegador.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Prazo para responder ao diálogo de desbloqueio da carteira.
const UNLOCK_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// Espera base entre tentativas de revogação.
const REVOKE_RETRY: Duration = Duration::from_secs(1);

fn store() -> SecretServiceStore {
    SecretServiceStore::interactive(UNLOCK_TIMEOUT)
}

pub fn run(cmd: &str, reset: bool) -> ExitCode {
    match cmd {
        "login" => login(reset),
        "status" => status(),
        "logout" => logout(),
        _ => ExitCode::from(2),
    }
}

/// Pergunta de consentimento, depois do aviso ([`chatgpt::CONSENT_NOTICE`]).
const CONSENT_PROMPT: &str = "Você aceita que o texto ditado seja enviado à OpenAI? [s/N] ";

/// Só um "sim" explícito vale; vazio, EOF ou qualquer outra coisa é "não".
fn accepted(answer: &str) -> bool {
    matches!(
        answer.trim().to_lowercase().as_str(),
        "s" | "sim" | "y" | "yes"
    )
}

fn login(reset: bool) -> ExitCode {
    eprint!("{}\n\n{CONSENT_PROMPT}", chatgpt::CONSENT_NOTICE);
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() || !accepted(&answer) {
        eprintln!("\nSem aceite: nada foi feito. O texto ditado continua só no computador.");
        return ExitCode::FAILURE;
    }
    if reset {
        eprintln!(
            "--reset: o ToolBox será registrado de novo nesta conta (o computador é o mesmo)."
        );
    }
    let open = |url: &str| {
        eprintln!("\nAbrindo o navegador. Se ele não abrir, acesse:\n{url}\n");
        if let Err(e) = chatgpt::open_browser(url) {
            eprintln!("(xdg-open falhou: {e})");
        }
        eprintln!("Aguardando a autorização (até 5 min)…");
    };
    let options = LoginOptions {
        consent: true,
        reset,
    };
    match chatgpt::login(
        &store(),
        &Endpoints::openai(),
        &open,
        LOGIN_TIMEOUT,
        options,
    ) {
        Ok(report) => {
            let who = report.email.as_deref().unwrap_or("conta ChatGPT");
            println!(
                "Conectado: {who}{}.",
                if report.registered {
                    " (ToolBox registrado nesta conta)"
                } else {
                    ""
                }
            );
            if report.plan_enabled {
                println!(
                    "Uso do plano: habilitado. Envio do texto à OpenAI: autorizado (registrado na \
                     carteira).\nOs modos de IA do ditado já usam a assinatura (provedor \
                     `chatgpt`). Se o seu config.toml tiver `consent = false` nesse provedor, \
                     ele vence: apague a linha."
                );
                ExitCode::SUCCESS
            } else {
                println!(
                    "Uso do plano: NÃO autorizado nesta conta (escopo chatgpt.tokens.use.direct \
                     não concedido). Autorize nas configurações do ChatGPT e rode o login de novo."
                );
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("login ChatGPT falhou: {e}");
            ExitCode::FAILURE
        }
    }
}

fn status() -> ExitCode {
    match chatgpt::status(&store()) {
        Ok(LoginStatus::NotRegistered) => {
            println!("ChatGPT: sem login (toolboxd chatgpt login)");
            ExitCode::FAILURE
        }
        Ok(LoginStatus::SignedOut { email }) => {
            println!(
                "ChatGPT: desconectado{}; o registro deste computador foi mantido \
                 (toolboxd chatgpt login)",
                email.map(|e| format!(" ({e})")).unwrap_or_default()
            );
            ExitCode::FAILURE
        }
        Ok(LoginStatus::SignedIn {
            email,
            plan_enabled,
            consent,
            expires_in,
            can_refresh,
        }) => {
            println!(
                "ChatGPT: conectado{}",
                email.map(|e| format!(" ({e})")).unwrap_or_default()
            );
            println!(
                "uso do plano: {}",
                if plan_enabled {
                    "habilitado"
                } else {
                    "não autorizado"
                }
            );
            println!(
                "envio do texto à OpenAI: {}",
                if consent {
                    "autorizado no login"
                } else {
                    "sem aceite no login (rode o login de novo, ou consent = true no config)"
                }
            );
            if expires_in > 0 {
                println!("token de acesso: válido por {} min", expires_in / 60);
            } else {
                println!("token de acesso: expirado");
            }
            println!(
                "renovação automática: {}",
                if can_refresh { "sim" } else { "não" }
            );
            if plan_enabled {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("ChatGPT: credenciais inacessíveis: {e}");
            ExitCode::FAILURE
        }
    }
}

fn logout() -> ExitCode {
    match chatgpt::logout(&store(), &Endpoints::openai(), REVOKE_RETRY) {
        Ok(LogoutReport::NothingToDo) => {
            println!("ChatGPT: nenhuma sessão para encerrar (aceite de envio apagado).");
            ExitCode::SUCCESS
        }
        Ok(LogoutReport::SignedOut {
            revoked,
            consent_error,
        }) => {
            println!("{}", logout_message(revoked, consent_error.as_ref()));
            if consent_error.is_some() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            eprintln!("ChatGPT: falha ao apagar a sessão: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Resultado do logout com sessão: revogação e aceite, cada um dito separadamente.
fn logout_message(revoked: bool, consent_error: Option<&SecretError>) -> String {
    let mut out = String::from("ChatGPT: sessão apagada da carteira");
    match consent_error {
        None => out.push_str(" junto com o aceite de envio"),
        Some(e) => out.push_str(&format!(
            ", mas o aceite de envio NÃO foi apagado ({e}): rode `toolboxd chatgpt logout` de \
             novo ou declare consent = false em [dictation.providers.chatgpt]"
        )),
    }
    if revoked {
        out.push_str("; sessão revogada no servidor.");
    } else {
        out.push_str(
            "; a revogação no servidor NÃO foi confirmada. Para garantir, desconecte o ToolBox \
             nas configurações do ChatGPT (depois disso, entre de novo com `toolboxd chatgpt \
             login --reset`).",
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_yes_counts_as_consent() {
        for yes in ["s\n", "S", " sim ", "SIM\n", "y", "yes"] {
            assert!(accepted(yes), "{yes:?}");
        }
        for no in ["", "\n", "n", "não", "nao", "talvez", "ss", "sim, mas"] {
            assert!(!accepted(no), "{no:?}");
        }
        // O aviso diz para onde o texto vai e como desfazer.
        assert!(chatgpt::CONSENT_NOTICE.contains("OpenAI") && CONSENT_PROMPT.contains("[s/N]"));
        assert!(chatgpt::CONSENT_NOTICE.contains("chatgpt logout"));
    }

    #[test]
    fn logout_message_reports_revocation_and_consent_separately() {
        let ok = logout_message(true, None);
        assert!(ok.contains("aceite de envio") && ok.contains("revogada"));
        assert!(!ok.contains("NÃO"));
        let e = SecretError::Io("prazo".into());
        let both = logout_message(true, Some(&e));
        assert!(both.contains("aceite de envio NÃO foi apagado") && both.contains("revogada"));
        let neither = logout_message(false, Some(&e));
        assert!(neither.contains("aceite de envio NÃO") && neither.contains("revogação"));
    }
}
