//! `POST {base}/chat/completions` com `stream: true` (SSE): OpenAI, OpenRouter,
//! Groq e Ollama `/v1`. O cancelamento é verificado entre os pedaços do stream.

use std::{
    io::{BufRead, BufReader, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use serde::Deserialize;
use toolbox_core::rewrite::{ProviderError, RewriteOutput, RewriteProvider, RewriteRequest};

use super::{Endpoint, TEMPERATURE, chat_messages, content_limit, map_io};

/// Total de bytes do stream (cada token chega com ~200 bytes de envelope).
const MAX_STREAM_BYTES: u64 = 4 * 1024 * 1024;
/// Linha SSE mais longa aceita.
const MAX_LINE_BYTES: u64 = 64 * 1024;

#[derive(Debug)]
pub struct OpenAiCompatible {
    endpoint: Endpoint,
}

impl OpenAiCompatible {
    pub fn new(endpoint: Endpoint) -> Self {
        Self { endpoint }
    }
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize, Default)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
}

impl RewriteProvider for OpenAiCompatible {
    fn id(&self) -> &str {
        &self.endpoint.name
    }

    fn is_local(&self) -> bool {
        self.endpoint.local
    }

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
            "stream": true,
            "temperature": TEMPERATURE,
        })
        .to_string();
        let response =
            self.endpoint
                .post("/chat/completions", &body, "text/event-stream", deadline)?;
        let reader = response
            .into_body()
            .into_with_config()
            .limit(MAX_STREAM_BYTES)
            .reader();
        let mut reader = BufReader::new(reader);
        let limit = content_limit(req);
        let mut text = String::new();
        let mut model = None;
        let mut line = String::new();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ProviderError::Cancelled);
            }
            line.clear();
            let read = (&mut reader)
                .take(MAX_LINE_BYTES)
                .read_line(&mut line)
                .map_err(|e| map_io(&e))?;
            if read == 0 {
                // Fim sem `[DONE]`: o stream foi cortado.
                return Err(ProviderError::Incomplete);
            }
            if !line.ends_with('\n') && read as u64 == MAX_LINE_BYTES {
                return Err(ProviderError::TooLarge);
            }
            let Some(data) = line.trim_end().strip_prefix("data:") else {
                // Comentários (`:`), `event:`, `id:` e linhas vazias.
                continue;
            };
            let data = data.trim_start();
            if data == "[DONE]" {
                break;
            }
            let chunk: Chunk =
                serde_json::from_str(data).map_err(|_| ProviderError::BadResponse)?;
            if model.is_none() {
                model = chunk.model;
            }
            for choice in chunk.choices {
                if choice.delta.refusal.is_some_and(|r| !r.is_empty()) {
                    return Err(ProviderError::Refused);
                }
                if let Some(piece) = choice.delta.content {
                    text.push_str(&piece);
                }
                match choice.finish_reason.as_deref() {
                    Some("length") => return Err(ProviderError::Incomplete),
                    Some("content_filter") => return Err(ProviderError::Refused),
                    _ => {}
                }
            }
            if text.len() > limit {
                return Err(ProviderError::TooLarge);
            }
        }
        Ok(RewriteOutput {
            text,
            model: model.unwrap_or_else(|| self.endpoint.model.clone()),
        })
    }
}
