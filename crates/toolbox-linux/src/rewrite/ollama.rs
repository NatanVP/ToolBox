//! Ollama pela API nativa (`/api/chat`), para controlar o raciocínio do Qwen3
//! (`think: false`) e o descarregamento do modelo (`keep_alive`).

use std::{sync::atomic::AtomicBool, time::Instant};

use serde::Deserialize;
use toolbox_core::rewrite::{ProviderError, RewriteOutput, RewriteProvider, RewriteRequest};

use super::{Endpoint, TEMPERATURE, body_limit, chat_messages, content_limit, map_ureq};

/// Quanto o modelo fica carregado depois do pedido (VRAM dividida com o Parakeet).
const KEEP_ALIVE: &str = "5m";
/// Contexto curto: prompt-base + até 8 KiB de entrada.
const NUM_CTX: u32 = 2048;

#[derive(Debug)]
pub struct Ollama {
    endpoint: Endpoint,
}

impl Ollama {
    pub fn new(endpoint: Endpoint) -> Self {
        Self { endpoint }
    }
}

#[derive(Deserialize)]
struct ChatResponse {
    #[serde(default)]
    model: Option<String>,
    message: Option<ChatMessage>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    done_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChatMessage {
    #[serde(default)]
    content: String,
}

impl RewriteProvider for Ollama {
    fn id(&self) -> &str {
        &self.endpoint.name
    }

    fn is_local(&self) -> bool {
        self.endpoint.local
    }

    /// Sem stream: o cancelamento é verificado antes do pedido; durante a espera
    /// vale o prazo total (o chamador já respondeu ao hook e só descarta o resultado).
    fn rewrite(
        &self,
        req: &RewriteRequest<'_>,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<RewriteOutput, ProviderError> {
        self.endpoint.precheck(req, deadline, cancel)?;
        let body = serde_json::json!({
            "model": self.endpoint.model,
            "messages": chat_messages(req),
            "stream": false,
            "think": false,
            "keep_alive": KEEP_ALIVE,
            "options": { "num_ctx": NUM_CTX, "temperature": TEMPERATURE },
        })
        .to_string();
        let response = self
            .endpoint
            .post("/api/chat", &body, "application/json", deadline)?;
        let bytes = response
            .into_body()
            .into_with_config()
            .limit(body_limit(req))
            .read_to_vec()
            .map_err(|e| map_ureq(&e))?;
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ProviderError::Cancelled);
        }
        let parsed: ChatResponse =
            serde_json::from_slice(&bytes).map_err(|_| ProviderError::BadResponse)?;
        if !parsed.done || parsed.done_reason.as_deref() == Some("length") {
            return Err(ProviderError::Incomplete);
        }
        let text = parsed.message.ok_or(ProviderError::BadResponse)?.content;
        if text.len() > content_limit(req) {
            return Err(ProviderError::TooLarge);
        }
        Ok(RewriteOutput {
            text,
            model: parsed.model.unwrap_or_else(|| self.endpoint.model.clone()),
        })
    }
}
