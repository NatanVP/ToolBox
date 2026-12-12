//! Execução explícita do passo Pedir à IA com o provedor do Texto com IA.

use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use toolbox_core::{
    Config,
    action::TextAiOp,
    dictation::{DEFAULT_PROVIDER, ProviderKind},
    rewrite::{self, AppKind, ProviderError, RewriteProvider, RewriteRequest},
    studio::{AI_INSTRUCTION_MAX, ToolError, system_random},
};

const DEADLINE: Duration = Duration::from_secs(20);

pub(super) struct Job {
    pub index: usize,
    pub run: u64,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<String, ToolError>>,
}

impl Job {
    pub fn spawn(
        ctx: egui::Context,
        index: usize,
        run: u64,
        text: String,
        instruction: String,
        provider: Option<Arc<dyn RewriteProvider>>,
        cfg_dir: Option<PathBuf>,
    ) -> Result<Self, ToolError> {
        let (send, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        thread::Builder::new()
            .name("toolbox-studio-ia".into())
            .spawn(move || {
                let _wake = Wake(ctx);
                // O envio termina antes do repaint, mesmo se a thread encerrar com pânico.
                let sender = send;
                let result = match provider {
                    Some(provider) => ask(provider.as_ref(), &text, &instruction, &worker_cancel),
                    None => real_provider(cfg_dir.as_deref())
                        .and_then(|provider| ask(&provider, &text, &instruction, &worker_cancel)),
                };
                let _ = sender.send(result);
            })
            .map_err(|_| error("Não foi possível iniciar a IA."))?;
        Ok(Self {
            index,
            run,
            cancel,
            result,
        })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn take_result(&self) -> Option<Result<String, ToolError>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(error("A IA parou de responder."))),
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

fn real_provider(dir: Option<&Path>) -> Result<toolbox_linux::rewrite::ChatGpt, ToolError> {
    let dir = dir.ok_or_else(|| error("A pasta de configurações está indisponível."))?;
    let source = crate::storage::read_config(&dir.join("config.toml"))
        .map_err(|_| error("Não foi possível ler as configurações."))?;
    let cfg =
        Config::from_toml_str(&source).map_err(|_| error("Revise as configurações do ChatGPT."))?;
    let provider = cfg
        .dictation
        .provider(DEFAULT_PROVIDER)
        .filter(|provider| provider.kind == ProviderKind::Chatgpt)
        .ok_or_else(|| error("Configure o provedor ChatGPT nas configurações."))?;
    Ok(toolbox_linux::rewrite::chatgpt_provider(
        DEFAULT_PROVIDER,
        &provider,
    ))
}

pub(super) fn validate(text: &str, instruction: &str) -> Result<(), ToolError> {
    if instruction.trim().is_empty() {
        return Err(error("Digite uma instrução."));
    }
    if instruction.chars().take(AI_INSTRUCTION_MAX + 1).count() > AI_INSTRUCTION_MAX {
        return Err(error("A instrução deve ter até 500 caracteres."));
    }
    rewrite::input_ok(text).map_err(|_| error("O texto passa do limite de 8 KiB para a IA."))
}

fn ask(
    provider: &dyn RewriteProvider,
    text: &str,
    instruction: &str,
    cancel: &AtomicBool,
) -> Result<String, ToolError> {
    let mut entropy = [0; 8];
    system_random(&mut entropy)?;
    let canary = rewrite::canary(u64::from_ne_bytes(entropy));
    let mode = rewrite::text_mode(TextAiOp::Custom, text, Some(instruction), provider.id());
    let request = RewriteRequest {
        mode: &mode,
        text,
        glossary: &[],
        app_hint: AppKind::Editor,
        canary: &canary,
    };
    let output = provider
        .rewrite(&request, Instant::now() + DEADLINE, cancel)
        .map_err(|err| {
            error(match err {
                ProviderError::Auth => "Entre com o ChatGPT nas configurações",
                ProviderError::Consent => "Autorize o envio ao ChatGPT nas configurações.",
                ProviderError::SecretStore => "Abra a Carteira do KDE.",
                ProviderError::Network => "Sem rede ou ChatGPT fora do ar.",
                ProviderError::Timeout => "O ChatGPT demorou demais.",
                ProviderError::Quota { .. } => "Limite de uso do ChatGPT atingido.",
                ProviderError::Cancelled => "Pedido cancelado.",
                _ => "O ChatGPT não entregou uma resposta válida.",
            })
        })?;
    rewrite::validate_output_detailed(&request, &output.text)
        .map_err(|_| error("O ChatGPT não entregou uma resposta válida."))
}

fn error(message: &str) -> ToolError {
    ToolError::Invalid {
        message: message.into(),
    }
}
