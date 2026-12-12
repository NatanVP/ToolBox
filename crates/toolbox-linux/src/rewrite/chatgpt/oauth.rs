//! OAuth do Sign in with ChatGPT para apps de código aberto, implementado a partir da
//! documentação pública (`developers.openai.com/siwc/token-sharing-open-source/sign-in`,
//! `profiles-and-sessions`, `errors-and-recovery`) e das RFCs 6749, 7009 e 7636. Nenhum código
//! do DevKit SIWC (licença não comercial) foi usado.
//!
//! Peças: PKCE S256, `state` e `nonce` aleatórios, URL de autorização, callback HTTP em
//! `127.0.0.1` com porta efêmera e prazo, troca do código, renovação, revogação e validação do
//! ID token (RS256 contra o JWKS publicado). Nada aqui registra tokens, código ou `state`.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde::Deserialize;

use crate::rewrite::secrets::Secret;

/// Ponto de entrada do primeiro registro; nunca é o `client_id` salvo.
pub const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
/// Nome do app no registro dinâmico (`agent_name_hint`), igual em toda instalação.
pub const AGENT_NAME: &str = "ToolBox";
/// Identidade + uso do plano ChatGPT + renovação.
pub const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// Sem este escopo concedido, o login vale mas o plano não pode ser usado.
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
/// `resource` da autorização, da troca e da renovação.
pub const RESOURCE: &str = "https://api.openai.com/v1";
/// Caminho fixo do callback (só a porta varia entre logins).
pub const CALLBACK_PATH: &str = "/auth/callback";
/// Folga de relógio aceita no `exp` do ID token.
const CLOCK_SKEW_SECS: u64 = 5;
/// Pedido HTTP do navegador no callback: só a linha de pedido e cabeçalhos.
const MAX_CALLBACK_BYTES: usize = 16 * 1024;
/// Prazo de leitura de uma conexão do callback (um navegador manda tudo de uma vez).
const CALLBACK_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Respostas do servidor de autorização (tokens, JWKS, erros).
pub const MAX_AUTH_BODY: u64 = 256 * 1024;

/// URLs do servidor de autorização e da API. Em produção, [`Endpoints::openai`]; nos testes, um
/// servidor falso em loopback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub authorize: String,
    pub token: String,
    pub revoke: String,
    pub jwks: String,
    pub issuer: String,
    /// Base da API (`/models`, `/responses`), sem `/` no fim.
    pub api: String,
    /// Servidor em loopback (testes): sem proxy do ambiente.
    pub local: bool,
}

impl Endpoints {
    /// Valores do discovery `https://auth.openai.com/.well-known/openid-configuration`
    /// (consultado em 2026-12-03) e da documentação SIWC.
    pub fn openai() -> Self {
        Self {
            authorize: "https://auth.openai.com/api/accounts/authorize".into(),
            token: "https://auth.openai.com/api/accounts/oauth/token".into(),
            revoke: "https://auth.openai.com/api/accounts/oauth/revoke".into(),
            jwks: "https://auth.openai.com/.well-known/jwks.json".into(),
            issuer: "https://auth.openai.com".into(),
            api: toolbox_core::dictation::CHATGPT_BASE_URL.into(),
            local: false,
        }
    }
}

/// Falhas do OAuth, sem token, código ou mensagem do servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthError {
    Network,
    Timeout,
    /// Gerador aleatório do sistema indisponível.
    Random,
    /// Erro OAuth do servidor (`error`), já saneado.
    Grant(String),
    /// Status HTTP inesperado sem `error` legível.
    Status(u16),
    BadResponse,
    /// ID token recusado; o motivo é uma constante.
    IdToken(&'static str),
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OAuthError::Network => f.write_str("falha de rede"),
            OAuthError::Timeout => f.write_str("prazo esgotado"),
            OAuthError::Random => f.write_str("gerador aleatório indisponível"),
            OAuthError::Grant(code) => write!(f, "servidor recusou: {code}"),
            OAuthError::Status(status) => write!(f, "resposta HTTP {status}"),
            OAuthError::BadResponse => f.write_str("resposta inválida do servidor"),
            OAuthError::IdToken(why) => write!(f, "ID token inválido: {why}"),
        }
    }
}

impl std::error::Error for OAuthError {}

// ================================================================== aleatoriedade e PKCE

fn random_bytes<const N: usize>() -> Result<[u8; N], OAuthError> {
    let mut bytes = [0u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| OAuthError::Random)?;
    Ok(bytes)
}

/// 32 bytes aleatórios em base64url sem padding (43 caracteres): `state`, `nonce`, verificador.
pub fn random_token() -> Result<String, OAuthError> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<32>()?))
}

/// `code_challenge` S256 (RFC 7636 §4.2): base64url(SHA-256(verificador)) sem padding.
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()))
}

/// Identidade opaca e persistente do host: `urn:uuid:` + UUIDv4 (RFC 9562 §5.4), sem nada do
/// usuário ou da máquina.
pub fn new_host_id() -> Result<String, OAuthError> {
    let mut b = random_bytes::<16>()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

// ======================================================================= codificação de URL

/// Percent-encoding de um valor de query ou formulário (tudo fora de `A-Za-z0-9-._~`).
pub fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodifica um valor de query (`+` = espaço). `None` se inválido.
fn url_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Corpo `application/x-www-form-urlencoded`.
pub fn form(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

// ================================================================ autorização e callback

/// Uma tentativa de login. Registro novo: `client_id = dynamic_agent_client` com
/// `agent_name_hint`; retorno: o `client_id` emitido, com as dicas de conta.
#[derive(Debug)]
pub struct Authorize<'a> {
    pub client_id: &'a str,
    pub host_id: &'a str,
    pub redirect_uri: &'a str,
    pub state: &'a str,
    pub nonce: &'a str,
    pub challenge: &'a str,
    /// E-mail da conta registrada. Sem `id_token_hint`: a URL vai para o terminal, o argv do
    /// `xdg-open` e o histórico do navegador, e nunca leva tokens.
    pub login_hint: Option<&'a str>,
}

impl Authorize<'_> {
    pub fn registering(&self) -> bool {
        self.client_id == DYNAMIC_CLIENT
    }

    /// URL para o navegador do sistema, com cada valor codificado.
    pub fn url(&self, endpoint: &str) -> String {
        let mut fields: Vec<(&str, &str)> = vec![
            ("client_id", self.client_id),
            ("response_type", "code"),
            ("redirect_uri", self.redirect_uri),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", self.state),
            ("nonce", self.nonce),
            ("code_challenge", self.challenge),
            ("code_challenge_method", "S256"),
            ("ext_agent_host_id", self.host_id),
        ];
        if self.registering() {
            fields.push(("agent_name_hint", AGENT_NAME));
        } else if let Some(hint) = self.login_hint {
            fields.push(("login_hint", hint));
        }
        format!("{endpoint}?{}", form(&fields))
    }
}

/// Callback aceito (`state` conferido, sem erro).
#[derive(Debug, PartialEq, Eq)]
pub struct Callback {
    pub code: Secret,
    pub client_id: Option<String>,
    pub scope: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallbackError {
    /// Outro caminho (ex.: `/favicon.ico`): ignorado.
    NotCallback,
    /// Query malformada ou parâmetro repetido.
    Malformed,
    /// `state` ausente ou diferente: pode ser outra aba ou um ataque; ignorado.
    StateMismatch,
    /// O usuário (ou a política) negou, com o código OAuth saneado.
    Denied(String),
    /// `state` certo, mas sem `code`.
    MissingCode,
}

/// Comparação sem saída antecipada.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Código OAuth exibível: só `[a-z0-9_.-]`, até 64 bytes.
pub fn sanitize_code(code: &str) -> String {
    let clean: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .take(64)
        .collect();
    if clean.is_empty() {
        "desconhecido".into()
    } else {
        clean.to_ascii_lowercase()
    }
}

/// Interpreta o alvo do pedido (`/auth/callback?code=…&state=…`). O `state` é conferido antes
/// de qualquer outro campo, inclusive `error`.
pub fn parse_callback(target: &str, expected_state: &str) -> Result<Callback, CallbackError> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != CALLBACK_PATH {
        return Err(CallbackError::NotCallback);
    }
    let mut params: Vec<(String, String)> = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let key = url_decode(k).ok_or(CallbackError::Malformed)?;
        let value = url_decode(v).ok_or(CallbackError::Malformed)?;
        if params.iter().any(|(existing, _)| *existing == key) {
            return Err(CallbackError::Malformed);
        }
        params.push((key, value));
    }
    let mut take = |name: &str| {
        params
            .iter()
            .position(|(k, _)| k == name)
            .map(|i| params.swap_remove(i).1)
    };
    match take("state") {
        Some(state) if same(&state, expected_state) => {}
        _ => return Err(CallbackError::StateMismatch),
    }
    if let Some(error) = take("error") {
        return Err(CallbackError::Denied(sanitize_code(&error)));
    }
    let code = take("code")
        .filter(|c| !c.is_empty())
        .ok_or(CallbackError::MissingCode)?;
    Ok(Callback {
        code: Secret::new(code),
        client_id: take("client_id").filter(|c| !c.is_empty()),
        scope: take("scope"),
    })
}

/// Página devolvida ao navegador.
fn page(status: &str, message: &str) -> String {
    let body = format!(
        "<!DOCTYPE html><html lang=\"pt-BR\"><meta charset=\"utf-8\"><title>ToolBox</title>\
         <body style=\"font-family:sans-serif;margin:3em\"><p>{message}</p></body></html>"
    );
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Lê a linha de pedido de uma conexão e devolve o alvo de um `GET`. `deadline` vale para a
/// conexão inteira (não por `read`): um cliente que manda um byte de cada vez não segura o
/// laço do callback, que atende uma conexão por vez.
fn read_target(stream: &mut TcpStream, deadline: Instant) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < MAX_CALLBACK_BYTES {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        stream.set_read_timeout(Some(remaining)).ok()?;
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = std::str::from_utf8(&buf).ok()?;
    let line = head.lines().next()?;
    let mut parts = line.split(' ');
    match (parts.next(), parts.next()) {
        (Some("GET"), Some(target)) => Some(target.to_owned()),
        _ => None,
    }
}

/// Erros da espera pelo callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitError {
    Timeout,
    Denied(String),
    MissingCode,
    Io,
}

/// Espera o callback em `listener` até `deadline`, com `poll(2)` (sem polling ativo). Conexões
/// com outro caminho ou `state` errado recebem 404/400 e a espera continua.
pub fn wait_callback(
    listener: &TcpListener,
    expected_state: &str,
    deadline: Instant,
) -> Result<Callback, WaitError> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(WaitError::Timeout);
        }
        let mut fds = [libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        match crate::sys::poll(&mut fds, Some(remaining)) {
            Ok(0) => return Err(WaitError::Timeout),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(WaitError::Io),
        }
        let Ok((mut stream, peer)) = listener.accept() else {
            continue;
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        // Prazo total da conexão: até 5 s, nunca além do prazo do login.
        let conn_deadline = (Instant::now() + CALLBACK_READ_TIMEOUT).min(deadline);
        let Some(target) = read_target(&mut stream, conn_deadline) else {
            let _ = stream.write_all(page("400 Bad Request", "Pedido inválido.").as_bytes());
            continue;
        };
        let (reply, result) = match parse_callback(&target, expected_state) {
            Ok(callback) => (
                page(
                    "200 OK",
                    "Login concluído. Pode fechar esta aba e voltar ao terminal.",
                ),
                Some(Ok(callback)),
            ),
            Err(CallbackError::Denied(code)) => (
                page(
                    "200 OK",
                    "Acesso não autorizado. Nada foi salvo; pode fechar esta aba.",
                ),
                Some(Err(WaitError::Denied(code))),
            ),
            Err(CallbackError::MissingCode) => (
                page("400 Bad Request", "Resposta sem código de autorização."),
                Some(Err(WaitError::MissingCode)),
            ),
            Err(CallbackError::NotCallback) => (page("404 Not Found", "Não encontrado."), None),
            Err(CallbackError::StateMismatch | CallbackError::Malformed) => (
                page(
                    "400 Bad Request",
                    "Esta resposta não pertence ao login em andamento.",
                ),
                None,
            ),
        };
        let _ = stream.write_all(reply.as_bytes());
        if let Some(result) = result {
            return result;
        }
    }
}

// =========================================================================== HTTP de tokens

/// Resposta do endpoint de token (troca e renovação).
#[derive(Deserialize)]
pub struct TokenResponse {
    pub access_token: Secret,
    #[serde(default)]
    pub refresh_token: Option<Secret>,
    #[serde(default)]
    pub id_token: Option<Secret>,
    #[serde(default)]
    pub expires_in: Option<u64>,
    /// Escopos concedidos, separados por espaço.
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub token_type: Option<String>,
}

impl std::fmt::Debug for TokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenResponse")
            .field("expires_in", &self.expires_in)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: Option<serde_json::Value>,
}

/// Código de erro de um corpo OAuth (`{"error":"x"}`) ou estruturado (`{"error":{"code":"x"}}`).
pub fn error_code(body: &[u8]) -> Option<String> {
    let parsed: ErrorBody = serde_json::from_slice(body).ok()?;
    match parsed.error? {
        serde_json::Value::String(code) => Some(sanitize_code(&code)),
        serde_json::Value::Object(map) => {
            map.get("code").and_then(|c| c.as_str()).map(sanitize_code)
        }
        _ => None,
    }
}

fn map_transport(error: &ureq::Error) -> OAuthError {
    match crate::rewrite::map_ureq(error) {
        toolbox_core::rewrite::ProviderError::Timeout => OAuthError::Timeout,
        toolbox_core::rewrite::ProviderError::TooLarge
        | toolbox_core::rewrite::ProviderError::BadResponse => OAuthError::BadResponse,
        _ => OAuthError::Network,
    }
}

/// `POST` de formulário; devolve o status e o corpo (limitado).
pub fn post_form(
    endpoints: &Endpoints,
    url: &str,
    fields: &[(&str, &str)],
    deadline: Instant,
) -> Result<(u16, Vec<u8>), OAuthError> {
    let agent =
        crate::rewrite::agent_for(endpoints.local, deadline).map_err(|_| OAuthError::Timeout)?;
    let body = Secret::new(form(fields));
    let response = agent
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .send(body.expose())
        .map_err(|e| map_transport(&e))?;
    let status = response.status().as_u16();
    let bytes = response
        .into_body()
        .into_with_config()
        .limit(MAX_AUTH_BODY)
        .read_to_vec()
        .map_err(|e| map_transport(&e))?;
    Ok((status, bytes))
}

/// `GET` sem credencial (JWKS).
pub fn get_public(
    endpoints: &Endpoints,
    url: &str,
    deadline: Instant,
) -> Result<Vec<u8>, OAuthError> {
    let agent =
        crate::rewrite::agent_for(endpoints.local, deadline).map_err(|_| OAuthError::Timeout)?;
    let response = agent
        .get(url)
        .header("Accept", "application/json")
        .call()
        .map_err(|e| map_transport(&e))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(OAuthError::Status(status));
    }
    response
        .into_body()
        .into_with_config()
        .limit(MAX_AUTH_BODY)
        .read_to_vec()
        .map_err(|e| map_transport(&e))
}

fn token_result(status: u16, body: &[u8]) -> Result<TokenResponse, OAuthError> {
    if !(200..300).contains(&status) {
        return Err(match error_code(body) {
            Some(code) => OAuthError::Grant(code),
            None => OAuthError::Status(status),
        });
    }
    let tokens: TokenResponse =
        serde_json::from_slice(body).map_err(|_| OAuthError::BadResponse)?;
    if tokens.access_token.expose().is_empty()
        || tokens
            .token_type
            .as_deref()
            .is_some_and(|t| !t.eq_ignore_ascii_case("bearer"))
    {
        return Err(OAuthError::BadResponse);
    }
    Ok(tokens)
}

/// Troca do código (`authorization_code` com PKCE, sem segredo de cliente).
pub fn exchange_code(
    endpoints: &Endpoints,
    client_id: &str,
    code: &Secret,
    verifier: &Secret,
    redirect_uri: &str,
    deadline: Instant,
) -> Result<TokenResponse, OAuthError> {
    let (status, body) = post_form(
        endpoints,
        &endpoints.token,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("code", code.expose()),
            ("code_verifier", verifier.expose()),
            ("redirect_uri", redirect_uri),
            ("resource", RESOURCE),
        ],
        deadline,
    )?;
    token_result(status, &body)
}

/// Renovação com o `refresh_token` (rotativo), sem `scope` para manter a concessão.
pub fn refresh(
    endpoints: &Endpoints,
    client_id: &str,
    refresh_token: &Secret,
    deadline: Instant,
) -> Result<TokenResponse, OAuthError> {
    let (status, body) = post_form(
        endpoints,
        &endpoints.token,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", refresh_token.expose()),
            ("resource", RESOURCE),
        ],
        deadline,
    )?;
    token_result(status, &body)
}

/// Códigos de renovação que inutilizam o `refresh_token` (página de erros SIWC).
pub fn refresh_is_terminal(code: &str) -> bool {
    matches!(
        code,
        "invalid_grant"
            | "invalid_refresh_token"
            | "token_expired"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused"
            | "invalid_client"
    )
}

/// Revogação (RFC 7009) do `refresh_token`. 200 vazio = revogado (ou já inválido).
pub fn revoke(
    endpoints: &Endpoints,
    client_id: &str,
    refresh_token: &Secret,
    deadline: Instant,
) -> Result<(), OAuthError> {
    let (status, body) = post_form(
        endpoints,
        &endpoints.revoke,
        &[
            ("token", refresh_token.expose()),
            ("token_type_hint", "refresh_token"),
            ("client_id", client_id),
        ],
        deadline,
    )?;
    match status {
        200..=299 => Ok(()),
        _ => Err(match error_code(&body) {
            Some(code) => OAuthError::Grant(code),
            None => OAuthError::Status(status),
        }),
    }
}

// ================================================================================ ID token

/// Identidade validada do ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub subject: String,
    pub email: Option<String>,
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default, rename = "use")]
    usage: Option<String>,
    #[serde(default)]
    alg: Option<String>,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: serde_json::Value,
    #[serde(default)]
    azp: Option<String>,
    exp: u64,
    #[serde(default)]
    nonce: Option<String>,
    sub: String,
    #[serde(default)]
    email: Option<String>,
}

/// Valida um ID token RS256: assinatura pela chave `kid` do JWKS, `iss`, `aud` (e `azp`),
/// `exp` com folga de 5 s, `nonce` desta tentativa e `sub` não vazio.
pub fn validate_id_token(
    token: &str,
    jwks: &[u8],
    issuer: &str,
    client_id: &str,
    nonce: &str,
    now_unix: u64,
) -> Result<Identity, OAuthError> {
    let bad = OAuthError::IdToken;
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("formato"));
    };
    let header: JwtHeader = URL_SAFE_NO_PAD
        .decode(h)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or(bad("cabeçalho"))?;
    if header.alg != "RS256" {
        return Err(bad("algoritmo"));
    }
    let kid = header.kid.filter(|k| !k.is_empty()).ok_or(bad("sem kid"))?;
    let jwks: Jwks = serde_json::from_slice(jwks).map_err(|_| bad("JWKS"))?;
    let key = jwks
        .keys
        .iter()
        .find(|k| {
            k.kid.as_deref() == Some(kid.as_str())
                && k.kty == "RSA"
                && k.usage.as_deref().is_none_or(|u| u == "sig")
                && k.alg.as_deref().is_none_or(|a| a == "RS256")
        })
        .ok_or(bad("chave não encontrada"))?;
    let n = key
        .n
        .as_deref()
        .and_then(|n| URL_SAFE_NO_PAD.decode(n).ok())
        .ok_or(bad("chave"))?;
    let e = key
        .e
        .as_deref()
        .and_then(|e| URL_SAFE_NO_PAD.decode(e).ok())
        .ok_or(bad("chave"))?;
    let sig = URL_SAFE_NO_PAD.decode(s).map_err(|_| bad("assinatura"))?;
    let signed = &token[..h.len() + 1 + p.len()];
    signature::RsaPublicKeyComponents { n: &n, e: &e }
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &sig,
        )
        .map_err(|_| bad("assinatura"))?;
    let claims: Claims = URL_SAFE_NO_PAD
        .decode(p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or(bad("payload"))?;
    if claims.iss != issuer {
        return Err(bad("emissor"));
    }
    let audiences: Vec<&str> = match &claims.aud {
        serde_json::Value::String(a) => vec![a.as_str()],
        serde_json::Value::Array(list) => list.iter().filter_map(|a| a.as_str()).collect(),
        _ => Vec::new(),
    };
    if !audiences.contains(&client_id) {
        return Err(bad("audiência"));
    }
    if (audiences.len() > 1 || claims.azp.is_some()) && claims.azp.as_deref() != Some(client_id) {
        return Err(bad("azp"));
    }
    if claims.exp.saturating_add(CLOCK_SKEW_SECS) <= now_unix {
        return Err(bad("expirado"));
    }
    match claims.nonce {
        Some(n) if same(&n, nonce) => {}
        _ => return Err(bad("nonce")),
    }
    if claims.sub.is_empty() {
        return Err(bad("sub"));
    }
    Ok(Identity {
        subject: claims.sub,
        email: claims.email.filter(|e| !e.is_empty()),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Chave RSA 2048 gerada só para estes testes (`openssl genpkey`); não protege nada.
    const TEST_KEY: &[u8] = include_bytes!("testdata/test-only-rsa2048.pk8");

    /// Assina um JWT RS256 com a chave de teste; devolve (token, JWKS).
    pub(crate) fn signed_jwt(kid: &str, claims: &serde_json::Value) -> (String, String) {
        let pair = signature::RsaKeyPair::from_pkcs8(TEST_KEY).expect("chave de teste");
        let header = URL_SAFE_NO_PAD.encode(format!("{{\"alg\":\"RS256\",\"kid\":\"{kid}\"}}"));
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        let input = format!("{header}.{payload}");
        let mut sig = vec![0u8; pair.public().modulus_len()];
        pair.sign(
            &signature::RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            input.as_bytes(),
            &mut sig,
        )
        .expect("assina");
        let parts = signature::RsaPublicKeyComponents::<Vec<u8>>::from(pair.public());
        let jwks = serde_json::json!({"keys": [{
            "kty": "RSA", "kid": kid, "use": "sig", "alg": "RS256",
            "n": URL_SAFE_NO_PAD.encode(&parts.n), "e": URL_SAFE_NO_PAD.encode(&parts.e),
        }]});
        (
            format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig)),
            jwks.to_string(),
        )
    }

    #[test]
    fn pkce_matches_rfc7636_appendix_b() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let a = random_token().expect("aleatório");
        let b = random_token().expect("aleatório");
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
    }

    #[test]
    fn host_id_is_an_opaque_uuid_v4_urn() {
        let id = new_host_id().expect("id");
        assert!(id.starts_with("urn:uuid:"));
        let uuid = &id["urn:uuid:".len()..];
        assert_eq!(uuid.len(), 36);
        assert_eq!(&uuid[14..15], "4");
        assert!(matches!(&uuid[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(id, new_host_id().expect("id"));
    }

    #[test]
    fn authorize_url_has_every_parameter_encoded() {
        let auth = Authorize {
            client_id: DYNAMIC_CLIENT,
            host_id: "urn:uuid:1",
            redirect_uri: "http://127.0.0.1:5555/auth/callback",
            state: "s",
            nonce: "n",
            challenge: "c",
            login_hint: Some("a@b.example"),
        };
        let url = auth.url("https://auth.exemplo/authorize");
        assert!(url.starts_with("https://auth.exemplo/authorize?client_id=dynamic_agent_client&"));
        for part in [
            "response_type=code",
            "redirect_uri=http%3A%2F%2F127.0.0.1%3A5555%2Fauth%2Fcallback",
            "scope=openid%20profile%20email%20offline_access%20resource.invoke%20chatgpt.tokens.use.direct",
            "resource=https%3A%2F%2Fapi.openai.com%2Fv1",
            "code_challenge_method=S256",
            "ext_agent_host_id=urn%3Auuid%3A1",
            "agent_name_hint=ToolBox",
        ] {
            assert!(url.contains(part), "{part} em {url}");
        }
        // Registro novo não manda dicas de conta.
        assert!(!url.contains("login_hint"));
        let again = Authorize {
            client_id: "oaiapp_123",
            ..auth
        };
        let url = again.url("https://auth.exemplo/authorize");
        assert!(url.contains("login_hint=a%40b.example"));
        // Nunca um token na URL (ela vai para o terminal, o argv e o histórico do navegador).
        assert!(!url.contains("id_token_hint"));
        assert!(!url.contains("agent_name_hint"));
    }

    #[test]
    fn callback_requires_the_right_state_before_anything_else() {
        let ok = parse_callback(
            "/auth/callback?code=abc%2B1&scope=openid+chatgpt.tokens.use.direct&state=xyz&client_id=oaiapp_9",
            "xyz",
        )
        .expect("válido");
        assert_eq!(ok.code.expose(), "abc+1");
        assert_eq!(ok.client_id.as_deref(), Some("oaiapp_9"));
        assert_eq!(
            ok.scope.as_deref(),
            Some("openid chatgpt.tokens.use.direct")
        );
        assert_eq!(
            parse_callback("/auth/callback?code=abc&state=outro", "xyz"),
            Err(CallbackError::StateMismatch)
        );
        assert_eq!(
            parse_callback("/auth/callback?code=abc", "xyz"),
            Err(CallbackError::StateMismatch)
        );
        // Erro com state errado não é aceito como negação.
        assert_eq!(
            parse_callback("/auth/callback?error=access_denied&state=x", "xyz"),
            Err(CallbackError::StateMismatch)
        );
        assert_eq!(
            parse_callback("/auth/callback?error=access_denied&state=xyz", "xyz"),
            Err(CallbackError::Denied("access_denied".into()))
        );
        assert_eq!(
            parse_callback("/auth/callback?state=xyz", "xyz"),
            Err(CallbackError::MissingCode)
        );
        assert_eq!(
            parse_callback("/auth/callback?state=xyz&state=xyz&code=a", "xyz"),
            Err(CallbackError::Malformed)
        );
        assert_eq!(
            parse_callback("/callback?state=xyz&code=a", "xyz"),
            Err(CallbackError::NotCallback)
        );
        assert_eq!(
            parse_callback("/auth/callback?state=%ZZ&code=a", "xyz"),
            Err(CallbackError::Malformed)
        );
        assert_eq!(sanitize_code("<script>x</script>"), "scriptxscript");
    }

    #[test]
    fn callback_server_ignores_strangers_and_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = std::thread::spawn(move || {
            let send = |target: &str| {
                let mut s = TcpStream::connect(addr).expect("conecta");
                write!(s, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").expect("envia");
                let mut out = String::new();
                let _ = s.read_to_string(&mut out);
                out
            };
            let a = send("/favicon.ico");
            let b = send("/auth/callback?code=c&state=errado");
            let c = send("/auth/callback?code=c&state=certo&client_id=oaiapp_1");
            (a, b, c)
        });
        let got = wait_callback(&listener, "certo", Instant::now() + Duration::from_secs(5))
            .expect("callback");
        assert_eq!(got.code.expose(), "c");
        let (a, b, c) = client.join().expect("cliente");
        assert!(a.starts_with("HTTP/1.1 404"));
        assert!(b.starts_with("HTTP/1.1 400"));
        assert!(c.starts_with("HTTP/1.1 200") && c.contains("Login concluído"));
        let start = Instant::now();
        assert_eq!(
            wait_callback(
                &listener,
                "certo",
                Instant::now() + Duration::from_millis(200)
            ),
            Err(WaitError::Timeout)
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn slow_client_cannot_hold_the_callback_past_the_connection_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        // Um byte a cada 150 ms: cada `read` cumpriria um prazo por leitura de 5 s.
        let slow = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).expect("conecta");
            for b in b"GET /auth/callback?code=c&state=certo HTTP/1.1\r\n"
                .iter()
                .cycle()
                .take(60)
            {
                if s.write_all(&[*b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        });
        let (mut stream, _) = listener.accept().expect("aceita");
        let start = Instant::now();
        assert_eq!(
            read_target(&mut stream, Instant::now() + Duration::from_millis(500)),
            None
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        drop(stream);
        // E o laço inteiro respeita o prazo do login, mesmo com a conexão lenta pendurada.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let _slow2 = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).expect("conecta");
            for _ in 0..40 {
                if s.write_all(b"G").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        });
        let start = Instant::now();
        assert_eq!(
            wait_callback(
                &listener,
                "certo",
                Instant::now() + Duration::from_millis(700)
            ),
            Err(WaitError::Timeout)
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        let _ = slow.join();
    }

    #[test]
    fn id_token_checks_signature_and_claims() {
        let now = 1_900_000_000;
        let claims = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut c = serde_json::json!({
                "iss": "https://auth.exemplo", "aud": "oaiapp_1", "exp": now + 600,
                "nonce": "n1", "sub": "user-1", "email": "a@b.example",
            });
            f(&mut c);
            c
        };
        let check = |token: &str, jwks: &str| {
            validate_id_token(
                token,
                jwks.as_bytes(),
                "https://auth.exemplo",
                "oaiapp_1",
                "n1",
                now,
            )
        };
        let (token, jwks) = signed_jwt("k1", &claims(&|_| {}));
        assert_eq!(
            check(&token, &jwks),
            Ok(Identity {
                subject: "user-1".into(),
                email: Some("a@b.example".into())
            })
        );
        // Assinatura adulterada: troca o payload mantendo a assinatura.
        let (other, _) = signed_jwt("k1", &claims(&|c| c["sub"] = "intruso".into()));
        let mut forged: Vec<&str> = token.split('.').collect();
        forged[1] = other.split('.').nth(1).expect("payload");
        assert_eq!(
            check(&forged.join("."), &jwks),
            Err(OAuthError::IdToken("assinatura"))
        );
        // Chave desconhecida.
        let (t, _) = signed_jwt("k2", &claims(&|_| {}));
        assert_eq!(
            check(&t, &jwks),
            Err(OAuthError::IdToken("chave não encontrada"))
        );
        // Claims.
        for (why, f) in [
            (
                "emissor",
                &(|c: &mut serde_json::Value| c["iss"] = "https://outro".into())
                    as &dyn Fn(&mut serde_json::Value),
            ),
            ("audiência", &|c| c["aud"] = "oaiapp_2".into()),
            ("azp", &|c| {
                c["aud"] = serde_json::json!(["oaiapp_1", "outro"])
            }),
            ("expirado", &|c| c["exp"] = (now - 10).into()),
            ("nonce", &|c| c["nonce"] = "n2".into()),
            ("sub", &|c| c["sub"] = "".into()),
        ] {
            let (t, j) = signed_jwt("k1", &claims(f));
            assert_eq!(check(&t, &j), Err(OAuthError::IdToken(why)), "{why}");
        }
        // `alg: none` e formatos quebrados.
        let none = format!(
            "{}.{}.",
            URL_SAFE_NO_PAD.encode("{\"alg\":\"none\",\"kid\":\"k1\"}"),
            URL_SAFE_NO_PAD.encode(claims(&|_| {}).to_string())
        );
        assert_eq!(check(&none, &jwks), Err(OAuthError::IdToken("algoritmo")));
        assert_eq!(check("a.b", &jwks), Err(OAuthError::IdToken("formato")));
    }

    #[test]
    fn oauth_error_bodies_are_reduced_to_a_code() {
        assert_eq!(
            error_code(br#"{"error":"invalid_grant","error_description":"x"}"#).as_deref(),
            Some("invalid_grant")
        );
        assert_eq!(
            error_code(br#"{"error":{"code":"refresh_token_reused","message":"m"}}"#).as_deref(),
            Some("refresh_token_reused")
        );
        assert_eq!(error_code(b"<html>"), None);
        assert!(refresh_is_terminal("refresh_token_reused"));
        assert!(!refresh_is_terminal("temporarily_unavailable"));
        assert_eq!(form(&[("a b", "c&d=e")]), "a%20b=c%26d%3De");
    }
}
