//! Provedores de reescrita com HTTP bloqueante (`ureq`, sem Tokio — D9/D12).
//!
//! Cada pedido tem prazo total, limite de bytes lidos e flag de cancelamento.
//! Nunca registra o texto ditado, a resposta nem a chave: só provedor, bytes,
//! tempo e resultado. O código é portável; mora aqui até existir a segunda
//! plataforma (`docs/research/11-modos-de-ditado.md` §3.5).

pub mod chatgpt;
mod ollama;
mod openai;
// Segredos ficam em `src/secrets.rs` (plano do lote B), declarados aqui para o
// `lib.rs` ganhar uma única linha.
#[path = "../secrets.rs"]
pub mod secrets;

use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use toolbox_core::{
    dictation::{ProviderConfig, ProviderKind},
    rewrite::{ProviderError, RewriteProvider, RewriteRequest, input_ok, output_limit},
};

pub use chatgpt::ChatGpt;
pub use ollama::Ollama;
pub use openai::OpenAiCompatible;
use secrets::{Secret, SecretError, SecretSource};

/// Prazo para abrir a conexão (o total é o `deadline` do pedido).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Folga de bytes do envelope JSON sobre o conteúdo (campos, escapes).
const ENVELOPE_BYTES: usize = 16 * 1024;
/// Temperatura baixa: reescrita, não criação.
const TEMPERATURE: f64 = 0.2;

/// Falha ao montar um provedor a partir da configuração.
#[derive(Debug)]
pub enum BuildError {
    Secret(SecretError),
    /// O nome em `secret` não existe em nenhuma fonte.
    MissingSecret(String),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::Secret(e) => e.fmt(f),
            BuildError::MissingSecret(name) => {
                write!(f, "segredo `{name}` não encontrado (secrets.toml, 0600)")
            }
        }
    }
}

impl std::error::Error for BuildError {}

/// Monta o provedor `name` de `[dictation.providers.*]`, lendo a chave (se houver).
/// `chatgpt` não lê nada aqui: os tokens saem do Secret Service a cada pedido, sem diálogo.
pub fn build(
    name: &str,
    config: &ProviderConfig,
    secrets: &dyn SecretSource,
) -> Result<Box<dyn RewriteProvider>, BuildError> {
    if config.kind == ProviderKind::Chatgpt {
        return Ok(Box::new(chatgpt_provider(name, config)));
    }
    let key = match &config.secret {
        None => None,
        Some(secret) => Some(
            secrets
                .get(secret)
                .map_err(BuildError::Secret)?
                .ok_or_else(|| BuildError::MissingSecret(secret.clone()))?,
        ),
    };
    let endpoint = Endpoint {
        name: name.to_owned(),
        base_url: config.base_url.trim_end_matches('/').to_owned(),
        model: config.model.clone(),
        local: config.is_local(),
        consent: config.consent_declared(),
        key,
    };
    Ok(match config.kind {
        ProviderKind::Ollama => Box::new(Ollama::new(endpoint)),
        ProviderKind::OpenaiCompatible => Box::new(OpenAiCompatible::new(endpoint)),
        ProviderKind::Chatgpt => Box::new(chatgpt_provider(name, config)),
    })
}

/// Provedor `chatgpt` de produção: API da OpenAI e Secret Service sem diálogo, sem ativação
/// do serviço e com prazo curto (o daemon nunca abre a carteira no meio de um ditado).
pub fn chatgpt_provider(name: &str, config: &ProviderConfig) -> ChatGpt {
    ChatGpt::new(
        name.to_owned(),
        Some(config.model.clone()),
        config.consent,
        chatgpt::oauth::Endpoints::openai(),
        Box::new(chatgpt::store::SecretServiceStore::background()),
    )
}

/// Resultado de [`probe`] que não chegou a consultar o provedor.
#[derive(Debug)]
pub enum ProbeError {
    /// Remoto sem `consent = true` (ou, em `chatgpt`, sem o aceite do login): não é contatado.
    NoConsent,
    Build(BuildError),
    Provider(ProviderError),
    /// `chatgpt`: login ausente, sem permissão de plano ou carteira inacessível.
    Login(String),
    /// Não testado de propósito (ex.: token ChatGPT expirado, renovado no próximo uso).
    Skipped(&'static str),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProbeError::NoConsent => f.write_str("remoto sem consent = true; não contatado"),
            ProbeError::Build(e) => e.fmt(f),
            ProbeError::Provider(e) => e.fmt(f),
            ProbeError::Login(why) => f.write_str(why),
            ProbeError::Skipped(why) => f.write_str(why),
        }
    }
}

/// Diagnóstico (`toolboxd doctor`): um `GET` leve, sem texto ditado, dentro de `timeout`.
/// Ollama: `/api/tags`; OpenAI-compatível: `/models` (com a chave, se houver). Um remoto sem
/// consentimento nunca é contatado.
pub fn probe(
    name: &str,
    config: &ProviderConfig,
    secrets: &dyn SecretSource,
    timeout: Duration,
) -> Result<(), ProbeError> {
    if config.kind == ProviderKind::Chatgpt {
        let store = chatgpt::store::SecretServiceStore::background();
        return match chatgpt::probe(
            &store,
            &chatgpt::oauth::Endpoints::openai(),
            config.consent,
            timeout,
        ) {
            Ok(chatgpt::ProbeOutcome::Reachable) => Ok(()),
            Ok(chatgpt::ProbeOutcome::Expired) => Err(ProbeError::Skipped(
                "token expirado; o daemon o renova no próximo uso",
            )),
            Err(chatgpt::ProbeFailure::Provider(e)) => Err(ProbeError::Provider(e)),
            Err(chatgpt::ProbeFailure::NoConsent) => Err(ProbeError::NoConsent),
            // Carteira que não respondeu não é falta de login (mesma causa da bandeja).
            Err(chatgpt::ProbeFailure::Store(e)) if e.is_wallet_unavailable() => {
                Err(ProbeError::Provider(ProviderError::SecretStore))
            }
            Err(other) => Err(ProbeError::Login(other.to_string())),
        };
    }
    if !config.is_local() && !config.consent_declared() {
        return Err(ProbeError::NoConsent);
    }
    let key = match &config.secret {
        None => None,
        Some(secret) => Some(
            secrets
                .get(secret)
                .map_err(|e| ProbeError::Build(BuildError::Secret(e)))?
                .ok_or_else(|| ProbeError::Build(BuildError::MissingSecret(secret.clone())))?,
        ),
    };
    let endpoint = Endpoint {
        name: name.to_owned(),
        base_url: config.base_url.trim_end_matches('/').to_owned(),
        model: config.model.clone(),
        local: config.is_local(),
        consent: config.consent_declared(),
        key,
    };
    let path = match config.kind {
        ProviderKind::Ollama => "/api/tags",
        // `chatgpt` já respondeu acima.
        ProviderKind::OpenaiCompatible | ProviderKind::Chatgpt => "/models",
    };
    endpoint
        .get(path, Instant::now() + timeout)
        .map(drop)
        .map_err(ProbeError::Provider)
}

/// Dados comuns de um provedor HTTP.
#[derive(Debug)]
pub struct Endpoint {
    pub name: String,
    /// Sem `/` no fim.
    pub base_url: String,
    pub model: String,
    pub local: bool,
    pub consent: bool,
    pub key: Option<Secret>,
}

impl Endpoint {
    /// Verificações antes de qualquer conexão: cancelamento, consentimento,
    /// tamanho da entrada e prazo.
    fn precheck(
        &self,
        req: &RewriteRequest<'_>,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(), ProviderError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(ProviderError::Cancelled);
        }
        if !self.local && !self.consent {
            return Err(ProviderError::Consent);
        }
        input_ok(req.text)?;
        if Instant::now() >= deadline {
            return Err(ProviderError::Timeout);
        }
        Ok(())
    }

    /// Agente por pedido, com o prazo restante. Loopback nunca passa por proxy
    /// (a mesma lição do Handy, `e95d488`); remoto respeita o proxy do ambiente.
    fn agent(&self, deadline: Instant) -> Result<ureq::Agent, ProviderError> {
        agent_for(self.local, deadline)
    }

    /// `GET` sem corpo (diagnóstico); devolve a resposta 2xx ou o erro mapeado.
    fn get(
        &self,
        path: &str,
        deadline: Instant,
    ) -> Result<ureq::http::Response<ureq::Body>, ProviderError> {
        let url = format!("{}{path}", self.base_url);
        let mut request = self.agent(deadline)?.get(&url);
        if let Some(key) = &self.key {
            request = request.header("Authorization", &format!("Bearer {}", key.expose()));
        }
        let response = request.call().map_err(|e| map_ureq(&e))?;
        check_status(response)
    }

    /// `POST` de um corpo JSON; devolve a resposta 2xx ou o erro mapeado.
    fn post(
        &self,
        path: &str,
        body: &str,
        accept: &str,
        deadline: Instant,
    ) -> Result<ureq::http::Response<ureq::Body>, ProviderError> {
        let url = format!("{}{path}", self.base_url);
        let mut request = self
            .agent(deadline)?
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", accept);
        if let Some(key) = &self.key {
            request = request.header("Authorization", &format!("Bearer {}", key.expose()));
        }
        let response = request.send(body).map_err(|e| map_ureq(&e))?;
        check_status(response)
    }
}

/// Agente HTTP com o prazo restante até `deadline`, sem redirecionamentos e sem tratar status
/// como erro. Loopback nunca passa por proxy; remoto respeita o proxy do ambiente.
fn agent_for(local: bool, deadline: Instant) -> Result<ureq::Agent, ProviderError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(ProviderError::Timeout);
    }
    let proxy = if local {
        None
    } else {
        ureq::Proxy::try_from_env()
    };
    Ok(ureq::Agent::config_builder()
        .timeout_global(Some(remaining))
        .timeout_connect(Some(CONNECT_TIMEOUT.min(remaining)))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(proxy)
        .build()
        .into())
}

/// 401/403 → `Auth`, 429 → `Quota` com `retry-after`, 408/504 → `Timeout`.
fn check_status(
    response: ureq::http::Response<ureq::Body>,
) -> Result<ureq::http::Response<ureq::Body>, ProviderError> {
    let status = response.status().as_u16();
    match status {
        200..=299 => Ok(response),
        401 | 403 => Err(ProviderError::Auth),
        429 => {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            Err(ProviderError::Quota { retry_after })
        }
        408 | 504 => Err(ProviderError::Timeout),
        413 => Err(ProviderError::TooLarge),
        500..=599 => Err(ProviderError::Network),
        _ => Err(ProviderError::BadResponse),
    }
}

fn map_ureq(error: &ureq::Error) -> ProviderError {
    match error {
        ureq::Error::Timeout(_) => ProviderError::Timeout,
        ureq::Error::BodyExceedsLimit(_) => ProviderError::TooLarge,
        ureq::Error::Io(e) => map_io(e),
        ureq::Error::Protocol(_) => ProviderError::BadResponse,
        _ => ProviderError::Network,
    }
}

/// Erro de leitura do corpo: o `ureq` embrulha o próprio erro num `io::Error`.
fn map_io(error: &io::Error) -> ProviderError {
    if let Some(inner) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<ureq::Error>())
    {
        return map_ureq(inner);
    }
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ProviderError::Timeout,
        io::ErrorKind::InvalidData => ProviderError::BadResponse,
        _ => ProviderError::Network,
    }
}

/// Máximo de bytes do conteúdo gerado para esta entrada.
fn content_limit(req: &RewriteRequest<'_>) -> usize {
    output_limit(req.text.len())
}

/// Máximo de bytes do corpo de uma resposta não-stream.
fn body_limit(req: &RewriteRequest<'_>) -> u64 {
    // Escapes JSON (`\uXXXX`) podem sextuplicar o conteúdo.
    (content_limit(req).saturating_mul(6) + ENVELOPE_BYTES) as u64
}

/// Mensagens no formato `[{role, content}]`, comum aos dois protocolos.
fn chat_messages(req: &RewriteRequest<'_>) -> serde_json::Value {
    let m = toolbox_core::rewrite::build_messages(req);
    serde_json::json!([
        { "role": "system", "content": m.system },
        { "role": "user", "content": m.user },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        sync::Arc,
        thread::{self, JoinHandle},
    };
    use toolbox_core::rewrite::{AppKind, ModeSpec, RewriteOutput, Style};

    /// Servidor HTTP falso em `127.0.0.1`: aceita uma conexão, devolve o pedido
    /// cru pelo `JoinHandle` e responde com `respond`.
    fn serve(
        respond: impl FnOnce(&mut TcpStream) + Send + 'static,
    ) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("prazo");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut head = String::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("corpo");
            respond(&mut stream);
            head + "\r\n" + &String::from_utf8_lossy(&body)
        });
        (base, handle)
    }

    fn reply(
        status: &str,
        headers: &str,
        body: &str,
    ) -> impl FnOnce(&mut TcpStream) + Send + 'static {
        let text = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        move |s: &mut TcpStream| {
            let _ = s.write_all(text.as_bytes());
        }
    }

    fn endpoint(base: &str, key: Option<&str>) -> Endpoint {
        Endpoint {
            name: "teste".into(),
            base_url: base.into(),
            model: "modelo".into(),
            local: true,
            consent: false,
            key: key.map(|k| Secret::new(k.into())),
        }
    }

    fn mode() -> ModeSpec {
        ModeSpec {
            id: "corrigido".into(),
            style: Style::Natural,
            instruction: Style::Natural.instruction().into(),
            provider: Some("local".into()),
        }
    }

    fn run(
        provider: &dyn RewriteProvider,
        text: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<RewriteOutput, ProviderError> {
        let mode = mode();
        let req = RewriteRequest {
            mode: &mode,
            text,
            glossary: &[],
            app_hint: AppKind::Other,
            canary: "TBX-0000000000000001",
        };
        provider.rewrite(&req, Instant::now() + timeout, cancel)
    }

    const SECS: Duration = Duration::from_secs(5);

    #[test]
    fn ollama_success_sends_native_options_without_auth() {
        let body = r#"{"model":"qwen3:4b","message":{"role":"assistant","content":"Olá, mundo."},"done":true,"done_reason":"stop"}"#;
        let (base, server) = serve(reply("200 OK", "", body));
        let provider = Ollama::new(endpoint(&base, None));
        let out = run(&provider, "ola mundo", SECS, &AtomicBool::new(false)).expect("ok");
        assert_eq!(out.text, "Olá, mundo.");
        assert_eq!(out.model, "qwen3:4b");
        let request = server.join().expect("servidor");
        assert!(request.starts_with("POST /api/chat HTTP/1.1"));
        assert!(!request.to_ascii_lowercase().contains("authorization"));
        let json: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).expect("corpo")).expect("json");
        assert_eq!(json["think"], false);
        assert_eq!(json["stream"], false);
        assert_eq!(json["keep_alive"], "5m");
        assert_eq!(json["options"]["num_ctx"], 2048);
        assert_eq!(json["model"], "modelo");
        assert_eq!(
            json["messages"][1]["content"],
            "{\"transcricao\":\"ola mundo\",\"glossario\":[],\"destino\":\"outro\"}"
        );
        assert!(
            json["messages"][0]["content"]
                .as_str()
                .is_some_and(|s| s.contains("TBX-0000000000000001"))
        );
    }

    #[test]
    fn openai_streams_sse_with_bearer_key() {
        let sse = "data: {\"model\":\"gpt-x\",\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"Olá, \"}}]}\n\n\
                   : comentário\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"mundo.\"},\"finish_reason\":\"stop\"}]}\n\n\
                   data: [DONE]\n\n";
        let (base, server) = serve(reply("200 OK", "Content-Type: text/event-stream\r\n", sse));
        let provider = OpenAiCompatible::new(endpoint(&base, Some("chave-falsa")));
        let out = run(&provider, "ola mundo", SECS, &AtomicBool::new(false)).expect("ok");
        assert_eq!(out.text, "Olá, mundo.");
        assert_eq!(out.model, "gpt-x");
        let request = server.join().expect("servidor");
        assert!(request.starts_with("POST /chat/completions HTTP/1.1"));
        assert!(request.contains("Bearer chave-falsa"));
        assert!(request.contains("\"stream\":true"));
    }

    #[test]
    fn deadline_is_enforced_on_a_silent_server() {
        let (base, _server) = serve(|s| {
            thread::sleep(Duration::from_secs(2));
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        });
        let start = Instant::now();
        let result = run(
            &Ollama::new(endpoint(&base, None)),
            "oi",
            Duration::from_millis(300),
            &AtomicBool::new(false),
        );
        assert_eq!(result, Err(ProviderError::Timeout));
        assert!(start.elapsed() < Duration::from_millis(1500));
    }

    #[test]
    fn giant_responses_are_cut() {
        let content = "a".repeat(200_000);
        let body =
            format!("{{\"model\":\"m\",\"message\":{{\"content\":\"{content}\"}},\"done\":true}}");
        let (base, _server) = serve(reply("200 OK", "", &body));
        let result = run(
            &Ollama::new(endpoint(&base, None)),
            "oi",
            SECS,
            &AtomicBool::new(false),
        );
        assert_eq!(result, Err(ProviderError::TooLarge));

        let chunk = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}}}}]}}\n\n",
            "b".repeat(1000)
        );
        let (base, _server) = serve(move |s| {
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for _ in 0..50 {
                if s.write_all(chunk.as_bytes()).is_err() {
                    return;
                }
            }
        });
        let result = run(
            &OpenAiCompatible::new(endpoint(&base, None)),
            "oi",
            SECS,
            &AtomicBool::new(false),
        );
        assert_eq!(result, Err(ProviderError::TooLarge));
    }

    #[test]
    fn status_codes_map_to_errors() {
        let (base, _s) = serve(reply("429 Too Many Requests", "Retry-After: 7\r\n", "{}"));
        assert_eq!(
            run(
                &OpenAiCompatible::new(endpoint(&base, Some("k"))),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::Quota {
                retry_after: Some(Duration::from_secs(7))
            })
        );
        let (base, _s) = serve(reply("401 Unauthorized", "", "{\"error\":\"x\"}"));
        assert_eq!(
            run(
                &OpenAiCompatible::new(endpoint(&base, Some("k"))),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::Auth)
        );
        let (base, _s) = serve(reply("503 Service Unavailable", "", ""));
        assert_eq!(
            run(
                &Ollama::new(endpoint(&base, None)),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::Network)
        );
    }

    #[test]
    fn invalid_json_and_truncated_streams_are_rejected() {
        let (base, _s) = serve(reply("200 OK", "", "{nao e json"));
        assert_eq!(
            run(
                &Ollama::new(endpoint(&base, None)),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::BadResponse)
        );
        let (base, _s) = serve(reply(
            "200 OK",
            "",
            r#"{"message":{"content":"x"},"done":true,"done_reason":"length"}"#,
        ));
        assert_eq!(
            run(
                &Ollama::new(endpoint(&base, None)),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::Incomplete)
        );
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"meio\"}}]}\n\n";
        let (base, _s) = serve(reply("200 OK", "", sse));
        assert_eq!(
            run(
                &OpenAiCompatible::new(endpoint(&base, None)),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::Incomplete),
            "sem [DONE]"
        );
        let (base, _s) = serve(reply("200 OK", "", "data: {quebrado\n\n"));
        assert_eq!(
            run(
                &OpenAiCompatible::new(endpoint(&base, None)),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::BadResponse)
        );
        let refusal = "data: {\"choices\":[{\"delta\":{\"refusal\":\"não\"}}]}\n\ndata: [DONE]\n\n";
        let (base, _s) = serve(reply("200 OK", "", refusal));
        assert_eq!(
            run(
                &OpenAiCompatible::new(endpoint(&base, None)),
                "oi",
                SECS,
                &AtomicBool::new(false)
            ),
            Err(ProviderError::Refused)
        );
    }

    #[test]
    fn cancel_flag_stops_between_chunks() {
        let (base, _s) = serve(|s| {
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for _ in 0..20 {
                let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n";
                if s.write_all(chunk.as_bytes())
                    .and_then(|()| s.flush())
                    .is_err()
                {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(250));
            flag.store(true, Ordering::Relaxed);
        });
        let start = Instant::now();
        let result = run(
            &OpenAiCompatible::new(endpoint(&base, None)),
            "oi",
            SECS,
            &cancel,
        );
        assert_eq!(result, Err(ProviderError::Cancelled));
        assert!(start.elapsed() < Duration::from_millis(1500));
        canceller.join().expect("thread");
        // Já cancelado: nem conecta.
        assert_eq!(
            run(
                &Ollama::new(endpoint("http://127.0.0.1:9", None)),
                "oi",
                SECS,
                &cancel
            ),
            Err(ProviderError::Cancelled)
        );
    }

    #[test]
    fn prechecks_never_touch_the_network() {
        let no = AtomicBool::new(false);
        let mut remote = endpoint("https://exemplo.invalid", Some("k"));
        remote.local = false;
        assert_eq!(
            run(&OpenAiCompatible::new(remote), "oi", SECS, &no),
            Err(ProviderError::Consent)
        );
        let big = "a".repeat(toolbox_core::rewrite::MAX_INPUT_BYTES + 1);
        assert_eq!(
            run(
                &Ollama::new(endpoint("http://127.0.0.1:9", None)),
                &big,
                SECS,
                &no
            ),
            Err(ProviderError::TooLarge)
        );
        // Porta fechada em loopback: erro de rede, sem pânico.
        assert_eq!(
            run(
                &Ollama::new(endpoint("http://127.0.0.1:9", None)),
                "oi",
                SECS,
                &no
            ),
            Err(ProviderError::Network)
        );
    }

    #[test]
    fn probe_is_a_light_get_and_never_contacts_remote_without_consent() {
        let source = secrets::FileSecrets::new("/nao/existe/secrets.toml".into());
        let (base, server) = serve(reply("200 OK", "", r#"{"models":[]}"#));
        let mut ollama = ProviderConfig::local_ollama();
        ollama.base_url = format!("{base}/");
        probe("local", &ollama, &source, SECS).expect("alcançável");
        let request = server.join().expect("servidor");
        assert!(request.starts_with("GET /api/tags HTTP/1.1"), "{request}");
        assert!(!request.to_ascii_lowercase().contains("authorization"));

        let (base, server) = serve(reply("401 Unauthorized", "", ""));
        let openai = ProviderConfig {
            kind: ProviderKind::OpenaiCompatible,
            base_url: base,
            model: "m".into(),
            secret: None,
            consent: None,
        };
        assert!(matches!(
            probe("lan", &openai, &source, SECS),
            Err(ProbeError::Provider(ProviderError::Auth))
        ));
        assert!(server.join().expect("servidor").starts_with("GET /models "));

        // Remoto sem consentimento: erro antes de qualquer conexão (host inválido de propósito).
        let remote = ProviderConfig {
            base_url: "https://exemplo.invalid/v1".into(),
            ..openai.clone()
        };
        assert!(matches!(
            probe("nuvem", &remote, &source, SECS),
            Err(ProbeError::NoConsent)
        ));
        // Porta fechada: erro de rede dentro do prazo.
        let mut closed = ProviderConfig::local_ollama();
        closed.base_url = "http://127.0.0.1:9".into();
        assert!(matches!(
            probe("local", &closed, &source, Duration::from_secs(1)),
            Err(ProbeError::Provider(ProviderError::Network))
        ));
    }

    #[test]
    fn build_reads_secret_by_name_and_reports_missing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("secrets.toml");
        std::fs::write(&path, "nuvem = \"chave\"\n").expect("arquivo");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        let source = secrets::FileSecrets::new(path);
        let mut config = ProviderConfig {
            kind: ProviderKind::OpenaiCompatible,
            base_url: "https://api.exemplo.com/v1/".into(),
            model: "m".into(),
            secret: Some("nuvem".into()),
            consent: Some(true),
        };
        let provider = build("nuvem", &config, &source).expect("monta");
        assert_eq!(provider.id(), "nuvem");
        assert!(!provider.is_local());
        config.secret = Some("outra".into());
        let err = build("nuvem", &config, &source).err().expect("sem segredo");
        assert!(matches!(err, BuildError::MissingSecret(_)));
        let local = build("local", &ProviderConfig::local_ollama(), &source).expect("ollama");
        assert!(local.is_local());
        // `Debug` do endpoint nunca mostra a chave.
        let e = endpoint("http://x", Some("segredo-123"));
        assert!(!format!("{e:?}").contains("segredo-123"));
    }
}
