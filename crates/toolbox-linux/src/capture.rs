//! Portal Screenshot/PickColor, sob demanda e fora do laço de input.
//! Não registra URI, cor, caminho, pixels ou texto reconhecido.

use crate::clipboard::{ClipboardMonitor, SelectionContent};
use futures_lite::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;
use toolbox_core::Action;
use toolbox_core::action::ColorFormat;
use toolbox_core::rewrite::ProviderError;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// Teto do PNG da captura: cobre 8K (33 MP) e duas telas 4K com conteúdo pouco compressível.
pub const MAX_PNG: usize = 32 * 1024 * 1024;
/// Teto de pixels (largura × altura) e de cada lado, antes de qualquer decodificação.
pub const MAX_PIXELS: u64 = 40_000_000;
pub const MAX_SIDE: u32 = 16384;
const MAX_REPLY: u64 = 2 * 1024 * 1024 + 8192;
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const SCREENSHOT: &str = "org.freedesktop.portal.Screenshot";
static TOKEN: AtomicU64 = AtomicU64::new(1);
/// Modo privado do binário que roda o auxiliar de captura (salvar e Tesseract).
pub const WORKER_MODE: &str = "--toolbox-capture-worker";
/// Saudação do auxiliar (ver [`crate::isolated`]).
const HELLO: &[u8] = b"toolbox-capture-worker/1\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    Cancelled,
    Unavailable,
    Timeout,
    InvalidImage,
    Clipboard,
    Save,
    Ocr(String),
}
impl CaptureError {
    pub fn message(&self) -> &str {
        match self {
            Self::Cancelled => "captura cancelada",
            Self::Unavailable => "portal de captura indisponível ou resposta inválida",
            Self::Timeout => "portal/auxiliar não respondeu no prazo",
            Self::InvalidImage => {
                "captura PNG inválida ou acima de 32 MiB/40 megapixels/16384 px de lado"
            }
            Self::Clipboard => "não foi possível copiar o resultado",
            Self::Save => "não foi possível salvar a captura sem sobrescrever",
            Self::Ocr(message) => message,
        }
    }
}

/// Captura bem-sucedida: a frase curta para a pílula e, no conta-gotas, a cor escolhida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureOutcome {
    /// Frase fixa ou o próprio resultado pedido (o código da cor, o caminho salvo): vai para a
    /// pílula, nunca para o log.
    pub message: String,
    /// Cor escolhida no conta-gotas, em sRGB de 8 bits, para a amostra da pílula.
    pub color: Option<[u8; 3]>,
}
impl CaptureOutcome {
    fn text(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            color: None,
        }
    }
}

/// Monitor de clipboard já aberto pelo daemon (o do histórico), se houver.
pub type SharedMonitor = Arc<dyn Fn() -> Option<Arc<ClipboardMonitor>> + Send + Sync>;

/// Indicador de "processando" do daemon: devolve uma guarda que o tira quando cai.
pub type Progress = Arc<dyn Fn() -> Box<dyn Send> + Send + Sync>;

/// Aviso assíncrono das ações do menu de uma imagem fixada (`Ok` = informativo, `Err` = falha).
pub type PinNotice = Arc<dyn Fn(Result<String, String>) + Send + Sync>;

/// A frase do daemon para cada falha da IA no cartão de pergunta.
pub type DescribeAiError = Arc<dyn Fn(&ProviderError) -> String + Send + Sync>;

/// Prazo de uma pergunta sobre a tela (a resposta com imagem demora mais que um ditado).
const SCREEN_ASK_DEADLINE: Duration = Duration::from_secs(90);

/// Parte de clipboard de [`CaptureTools`], separada para os callbacks das imagens fixadas não
/// formarem ciclo de referência com o [`crate::pin::PinHandle`].
#[derive(Clone, Default)]
struct ClipboardSlot {
    shared: Option<SharedMonitor>,
    clipboard: Arc<Mutex<Option<Arc<ClipboardMonitor>>>>,
}

impl ClipboardSlot {
    fn offer(&self, content: SelectionContent) -> io::Result<()> {
        let monitor = match self.shared.as_ref().and_then(|f| f()) {
            Some(monitor) => monitor,
            None => {
                let mut owner = self
                    .clipboard
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match owner.as_ref() {
                    Some(monitor) => Arc::clone(monitor),
                    None => {
                        // Sem o histórico não há quem leia os eventos: o receptor descartado
                        // só faz o monitor ignorá-los.
                        let (tx, _rx) = std::sync::mpsc::channel();
                        let monitor = Arc::new(ClipboardMonitor::spawn(tx)?);
                        *owner = Some(Arc::clone(&monitor));
                        monitor
                    }
                }
            }
        };
        monitor.set_selection(content, Duration::from_secs(3))
    }
}

/// Fábrica da porta de voz (Handy) para o botão de microfone do cartão "Perguntar sobre a tela".
pub type ScreenAskVoiceFactory =
    Arc<dyn Fn() -> Arc<dyn crate::clip_window::VoiceCardPort> + Send + Sync>;

/// Uma operação interativa por vez. Copia pelo monitor compartilhado do daemon; só sem ele
/// (histórico desligado) abre um próprio, que vive até o daemon sair para manter a oferta.
#[derive(Clone)]
pub struct CaptureTools {
    busy: Arc<AtomicBool>,
    clip: ClipboardSlot,
    /// `consent` de `[dictation.providers.chatgpt]` no config; `Some(false)` bloqueia o OCR
    /// remoto mesmo com `cloud_consent = true` na ação. Atualizado na recarga do config.
    chatgpt_consent: Arc<Mutex<Option<bool>>>,
    /// Indicador mostrado durante o OCR (depois do recorte, que é interativo).
    ocr_progress: Arc<Mutex<Option<Progress>>>,
    /// Thread das imagens fixadas, iniciada sob demanda no primeiro `pin_region`.
    pin: Arc<Mutex<Option<Arc<crate::pin::PinHandle>>>>,
    /// Tema das próximas imagens fixadas e do próximo cartão "Perguntar sobre a tela": o de
    /// quem vem abrir (no início e na recarga, o geral). Cada captura guarda o dela ao começar.
    pin_theme: Arc<Mutex<toolbox_core::theme::Theme>>,
    /// Nome do tema de quem vem abrir (`None`: o geral): cada imagem fixada o guarda para a
    /// recarga resolvê-lo de novo.
    pin_origin: Arc<Mutex<Option<Arc<str>>>>,
    /// Tema geral em vigor: o da thread das imagens fixadas.
    pin_general: Arc<Mutex<toolbox_core::theme::Theme>>,
    /// Canal de avisos da pílula para "Copiar imagem" e "Salvar como PNG" nas imagens fixadas.
    pin_notice: Arc<Mutex<Option<PinNotice>>>,
    /// Canal de eventos do daemon para reportar falhas de integração das imagens fixadas.
    pin_events: Arc<Mutex<Option<std::sync::mpsc::Sender<toolbox_core::DaemonEvent>>>>,
    /// Cartão "Perguntar sobre a tela" aberto, no máximo um.
    screen_ask: Arc<Mutex<Option<crate::screen_ask::ScreenAskHandle>>>,
    /// Fábrica de porta de voz para o microfone do cartão "Perguntar sobre a tela".
    screen_ask_voice: Arc<Mutex<Option<ScreenAskVoiceFactory>>>,
    describe_ai_error: Arc<Mutex<Option<DescribeAiError>>>,
    /// Pedidos do modo mouse do controle (recorte, imagem fixada e cartão de pergunta).
    pad_holds: Arc<Mutex<Option<PadHolds>>>,
}

/// Fábricas dos guardas do modo mouse do controle, uma por ferramenta.
#[derive(Clone)]
pub struct PadHolds {
    /// Recorte e conta-gotas (a captura em andamento).
    pub capture: Progress,
    /// Imagem fixada na tela.
    pub pin: Progress,
    /// Cartão "Perguntar sobre a tela".
    pub screen_ask: Progress,
}
impl std::fmt::Debug for PadHolds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PadHolds").finish_non_exhaustive()
    }
}
impl Default for CaptureTools {
    fn default() -> Self {
        Self {
            busy: Arc::new(AtomicBool::new(false)),
            clip: ClipboardSlot::default(),
            chatgpt_consent: Arc::new(Mutex::new(None)),
            ocr_progress: Arc::new(Mutex::new(None)),
            pin: Arc::new(Mutex::new(None)),
            pin_theme: Arc::new(Mutex::new(toolbox_core::theme::Theme::toolbox())),
            pin_origin: Arc::new(Mutex::new(None)),
            pin_general: Arc::new(Mutex::new(toolbox_core::theme::Theme::toolbox())),
            pin_notice: Arc::new(Mutex::new(None)),
            pin_events: Arc::new(Mutex::new(None)),
            screen_ask: Arc::new(Mutex::new(None)),
            screen_ask_voice: Arc::new(Mutex::new(None)),
            describe_ai_error: Arc::new(Mutex::new(None)),
            pad_holds: Arc::new(Mutex::new(None)),
        }
    }
}
impl std::fmt::Debug for CaptureTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureTools").finish_non_exhaustive()
    }
}
impl CaptureTools {
    /// `shared` devolve o monitor do histórico de clipboard, quando ligado.
    pub fn new(shared: SharedMonitor) -> Self {
        Self {
            clip: ClipboardSlot {
                shared: Some(shared),
                clipboard: Arc::new(Mutex::new(None)),
            },
            ..Self::default()
        }
    }
    /// Tema da próxima abertura (o de quem vem abrir) e o nome dele, `origin` (`None`: o
    /// geral): as imagens já fixadas e o cartão já aberto continuam no tema de quem os abriu.
    pub fn set_opening_theme(&self, theme: &toolbox_core::theme::Theme, origin: Option<Arc<str>>) {
        *self
            .pin_theme
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = theme.clone();
        *self
            .pin_origin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = origin;
    }

    /// Nome do tema de quem vem abrir (`None`: o geral).
    pub fn opening_origin(&self) -> Option<Arc<str>> {
        self.pin_origin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Tema em que a próxima imagem fixada e o próximo cartão abrem.
    pub fn opening_theme(&self) -> toolbox_core::theme::Theme {
        self.pin_theme
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Temas em vigor (início e recarga): o geral fica para a thread das imagens fixadas, e
    /// cada imagem já fixada volta ao tema de quem a fixou, resolvido nestes temas (aplicado já
    /// se a thread estiver rodando). O tema da próxima abertura é o [`Self::set_opening_theme`].
    pub fn set_pin_themes(
        &self,
        general: &toolbox_core::theme::Theme,
        others: &Arc<[toolbox_core::theme::Theme]>,
    ) {
        *self
            .pin_general
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = general.clone();
        if let Some(handle) = self
            .pin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            handle.set_themes(general, others);
        }
    }
    /// Liga os avisos da pílula para "Copiar imagem" e "Salvar como PNG" das imagens fixadas.
    pub fn set_pin_notice(&self, notice: PinNotice) {
        *self
            .pin_notice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(notice);
    }
    /// Liga o canal de [`toolbox_core::DaemonEvent`] para reportar falhas de integração do pin.
    pub fn set_pin_events(&self, events: std::sync::mpsc::Sender<toolbox_core::DaemonEvent>) {
        *self
            .pin_events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(events);
    }
    /// Fecha todas as imagens fixadas e encerra a thread delas (usado no desligamento).
    pub fn close_pins(&self) {
        let handle = self
            .pin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        drop(handle);
    }
    /// Liga as frases de erro da IA mostradas no cartão de pergunta.
    pub fn set_ai_error_text(&self, describe: DescribeAiError) {
        *self
            .describe_ai_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(describe);
    }
    /// Liga a porta de voz (Handy) ao botão de microfone do cartão "Perguntar sobre a tela".
    pub fn set_screen_ask_voice(&self, factory: ScreenAskVoiceFactory) {
        *self
            .screen_ask_voice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(factory);
    }
    /// Fecha o cartão de pergunta, se houver (usado no desligamento).
    pub fn close_screen_ask(&self) {
        let handle = self
            .screen_ask
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        drop(handle);
    }
    /// Recebe o `consent` do provedor ChatGPT do config (início e recarga).
    pub fn set_chatgpt_consent(&self, consent: Option<bool>) {
        *self
            .chatgpt_consent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = consent;
    }
    /// Liga os pedidos do modo mouse do controle.
    pub fn set_pad_holds(&self, holds: PadHolds) {
        *self
            .pad_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(holds);
    }
    fn pad_holds(&self) -> Option<PadHolds> {
        self.pad_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    /// Liga o indicador de "processando" do OCR.
    pub fn set_ocr_progress(&self, progress: Progress) {
        *self
            .ocr_progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(progress);
    }
    /// O indicador do OCR em vigor agora, se houver. [`CaptureTools::spawn`] o guarda ao aceitar
    /// a captura: um `set_ocr_progress` depois (o de outro trabalho) não muda o dela.
    fn ocr_progress(&self) -> Option<Progress> {
        self.ocr_progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    fn chatgpt_consent(&self) -> Option<bool> {
        *self
            .chatgpt_consent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn spawn(
        &self,
        action: Action,
        done: impl FnOnce(Result<CaptureOutcome, CaptureError>) + Send + 'static,
    ) -> io::Result<()> {
        action
            .validate()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "ação de captura inválida"))?;
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "uma captura já está em andamento",
            ));
        }
        let state = self.clone();
        let ocr_progress = self.ocr_progress();
        let ask_screen = matches!(action, Action::AskScreen);
        // O tema de quem pediu a captura: a imagem fixada e o cartão abrem nele, mesmo que
        // outro gesto troque o tema durante o recorte.
        let theme = self.opening_theme();
        let origin = self.opening_origin();
        // O recorte e o conta-gotas precisam do mouse: o guarda vale até o fim da seleção
        // (em erro, cancelamento ou pânico cai junto com a thread).
        let mut pad_hold = self.pad_holds().map(|holds| (holds.capture)());
        let result = std::thread::Builder::new()
            .name("toolbox-capture".into())
            .spawn(move || {
                struct Release(Arc<AtomicBool>);
                impl Drop for Release {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _release = Release(state.busy.clone());
                let result = match action {
                    Action::PickColor { format } => {
                        portal_request(false, true).and_then(|values| {
                            let value = values.get("color").ok_or(CaptureError::Unavailable)?;
                            let rgb: (f64, f64, f64) = value
                                .try_clone()
                                .map_err(|_| CaptureError::Unavailable)?
                                .try_into()
                                .map_err(|_| CaptureError::Unavailable)?;
                            let rgb = [rgb.0, rgb.1, rgb.2];
                            let text = format_color(rgb, format)?;
                            state.copy(&text)?;
                            // O código vai para a pílula (é o resultado pedido), nunca para o log.
                            Ok(CaptureOutcome {
                                message: format!("{text} copiado"),
                                color: Some(color_bytes(rgb)),
                            })
                        })
                    }
                    Action::Screenshot { region, directory } => {
                        if spectacle_screenshot(region) {
                            // O Spectacle salva/copia como o usuário configurou nele.
                            tracing::info!(caminho = "spectacle", "captura de tela");
                            Ok(CaptureOutcome::text("Captura aberta no Spectacle"))
                        } else {
                            tracing::info!(caminho = "portal", "captura de tela");
                            screenshot(region).and_then(|png| {
                                let result = run_helper(HelperRequest {
                                    op: HelperOp::Save,
                                    png: encode_png(&png),
                                    directory,
                                    language: "auto".into(),
                                })?;
                                Ok(CaptureOutcome::text(format!("Captura salva em {result}")))
                            })
                        }
                    }
                    Action::Ocr {
                        cloud_consent,
                        language,
                        model,
                    } => region_png().and_then(|png| {
                        // O recorte acabou: o reconhecimento não usa o mouse.
                        drop(pad_hold.take());
                        // Só o reconhecimento: o recorte é interativo e já tem a tela do portal.
                        let _busy = ocr_progress.as_ref().map(|progress| progress());
                        let text = crate::ocr::recognize(
                            &png,
                            &language,
                            cloud_consent,
                            state.chatgpt_consent(),
                            model,
                        )?;
                        state.copy(&text)?;
                        Ok(CaptureOutcome::text("Texto do recorte copiado"))
                    }),
                    Action::PinRegion => region_png().and_then(|png| {
                        drop(pad_hold.take());
                        let added = state.pin_image(png, &theme, origin)?;
                        Ok(CaptureOutcome::text(pin_outcome_message(added.eviction)))
                    }),
                    Action::AskScreen => region_png().and_then(|png| {
                        drop(pad_hold.take());
                        state.open_screen_ask(png, &theme)?;
                        Ok(CaptureOutcome::text(""))
                    }),
                    _ => Err(CaptureError::Unavailable),
                };
                drop(pad_hold);
                if !(ask_screen && speaks_for_itself(&result)) {
                    done(result);
                }
            });
        if result.is_err() {
            self.busy.store(false, Ordering::Release);
        }
        result.map(|_| ())
    }
    /// Abre o cartão sobre o recorte, no lugar do anterior. Nada sai da máquina aqui: o envio
    /// só acontece quando o usuário escolhe, e nunca com o consentimento do provedor revogado
    /// ou ausente.
    fn open_screen_ask(
        &self,
        png: Vec<u8>,
        theme: &toolbox_core::theme::Theme,
    ) -> Result<(), CaptureError> {
        self.close_screen_ask();
        let config_consent = self.chatgpt_consent();
        let blocked = crate::screen_ask::consent_block(config_consent);
        let describe = self
            .describe_ai_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let ask: crate::screen_ask::Ask = Arc::new(move |png, ask, cancel| {
            let provider = crate::rewrite::ChatGpt::new(
                "tela".into(),
                None,
                config_consent,
                crate::rewrite::chatgpt::oauth::Endpoints::openai(),
                Box::new(crate::rewrite::chatgpt::store::SecretServiceStore::background()),
            );
            let deadline = std::time::Instant::now() + SCREEN_ASK_DEADLINE;
            provider
                .ask_png(png, ask, deadline, cancel)
                .map_err(|e| match &describe {
                    Some(describe) => describe(&e),
                    None => e.to_string(),
                })
        });
        let clip = self.clip.clone();
        let copy: crate::screen_ask::CopyText =
            Arc::new(move |text| clip.offer(SelectionContent::plain_text(text)));
        let voice = self
            .screen_ask_voice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|factory| factory());
        let hold = self.pad_holds().map(|holds| (holds.screen_ask)());
        let handle =
            crate::screen_ask::screen_ask_voice_open(png, theme, blocked, ask, copy, voice, hold)
                .map_err(|_| CaptureError::Unavailable)?;
        *self
            .screen_ask
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
        Ok(())
    }

    fn pin_image(
        &self,
        png: Vec<u8>,
        theme: &toolbox_core::theme::Theme,
        origin: Option<Arc<str>>,
    ) -> Result<crate::pin::PinAdded, CaptureError> {
        let handle = self.ensure_pin()?;
        handle.pin_png_themed(png, theme, origin).map_err(|err| {
            if matches!(err, crate::pin::PinError::Unavailable) {
                let mut slot = self
                    .pin
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if slot.as_ref().is_some_and(|h| Arc::ptr_eq(h, &handle)) {
                    *slot = None;
                }
            }
            map_pin_error(err)
        })
    }

    fn ensure_pin(&self) -> Result<Arc<crate::pin::PinHandle>, CaptureError> {
        let mut slot = self
            .pin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = slot.as_ref()
            && existing.is_running()
        {
            return Ok(Arc::clone(existing));
        }
        let theme = self
            .pin_general
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let clip = self.clip.clone();
        let notice_slot = Arc::clone(&self.pin_notice);
        let events = self
            .pin_events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let callbacks = crate::pin::PinCallbacks {
            copy_png: Arc::new(move |bytes| {
                clip.offer(SelectionContent::image("image/png", Arc::from(bytes)))
            }),
            save_png: Arc::new(|bytes| save_pin_png(&bytes)),
            on_notice: Arc::new(move |res| {
                let cb = notice_slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                if let Some(cb) = cb {
                    cb(res);
                }
            }),
            events,
            on_empty: None,
            hold: self.pad_holds().map(|holds| holds.pin),
        };
        let handle = Arc::new(
            crate::pin::PinHandle::spawn(theme, callbacks)
                .map_err(|_| CaptureError::Unavailable)?,
        );
        *slot = Some(Arc::clone(&handle));
        Ok(handle)
    }

    fn copy(&self, text: &str) -> Result<(), CaptureError> {
        self.offer(SelectionContent::plain_text(text))
            .map_err(|_| CaptureError::Clipboard)
    }

    /// Põe `content` no CLIPBOARD pelo monitor compartilhado do daemon (ou pelo próprio, sem
    /// o histórico) e espera o compositor confirmar. Também serve às ferramentas de imagem,
    /// que devolvem ao clipboard a imagem copiada já processada.
    pub fn offer(&self, content: SelectionContent) -> io::Result<()> {
        self.clip.offer(content)
    }
}

/// No "Perguntar sobre a tela", o cartão é o próprio retorno e cancelar o recorte não faz
/// nada: só as falhas vão para a pílula.
fn speaks_for_itself(result: &Result<CaptureOutcome, CaptureError>) -> bool {
    matches!(result, Ok(_) | Err(CaptureError::Cancelled))
}

/// Mapeia o erro do serviço de imagens fixadas sem mascarar indisponibilidade ou prazo.
pub(crate) fn map_pin_error(err: crate::pin::PinError) -> CaptureError {
    match err {
        crate::pin::PinError::InvalidImage(_) => CaptureError::InvalidImage,
        crate::pin::PinError::Unavailable => CaptureError::Unavailable,
        crate::pin::PinError::Timeout => CaptureError::Timeout,
    }
}

/// Frase da pílula ao fixar um recorte (distingue limite de 8 de teto de memória SHM).
pub(crate) fn pin_outcome_message(eviction: crate::pin::PinEviction) -> &'static str {
    match eviction {
        crate::pin::PinEviction::None => "Imagem fixada na tela",
        crate::pin::PinEviction::LimitReached => {
            "Imagem fixada (a mais antiga foi fechada; limite de 8)"
        }
        crate::pin::PinEviction::MemoryBudget => {
            "Imagem fixada (a mais antiga foi fechada por limite de memória)"
        }
    }
}

/// Recorte de região pelo Spectacle, com fallback para o portal de captura.
fn region_png() -> Result<Vec<u8>, CaptureError> {
    spectacle_region_png().unwrap_or_else(|| screenshot(true))
}

/// Argumentos do Spectacle. `--new-instance` sempre abre a seleção: com um Spectacle já
/// aberto (a janela do print anterior), o atalho global age na instância existente e captura
/// na hora, sem deixar selecionar (visto no uso real; contorno citado nos relatos do KDE).
/// A seleção de região do Spectacle é a mesma do Meta+Shift+S (anotar, gravar); a tela
/// inteira usa `--current`, só o monitor onde está o cursor.
pub fn spectacle_args(region: bool) -> [&'static str; 2] {
    [
        if region { "--region" } else { "--current" },
        "--new-instance",
    ]
}

/// Espera entre a escolha no menu e a abertura do Spectacle: o clique que escolheu o item
/// termina antes de a seleção aparecer.
const SPECTACLE_AFTER_CLICK: Duration = Duration::from_millis(250);

/// Abre o Spectacle fora do sandbox do daemon (o mesmo lançador das ações `launch`, por
/// `systemd-run --user`), que salva/copia como o usuário configurou nele. `false` se o
/// Spectacle não existe ou não pôde ser iniciado: use o portal.
fn spectacle_screenshot(region: bool) -> bool {
    let Some(exe) =
        std::env::var_os("PATH").and_then(|p| crate::actions::find_in_path(&p, "spectacle"))
    else {
        return false;
    };
    std::thread::sleep(SPECTACLE_AFTER_CLICK);
    let mut command = std::process::Command::new(exe);
    command.args(spectacle_args(region));
    crate::actions::Launcher::from_env().spawn(command).is_ok()
}

/// Argumentos do Spectacle para o recorte do OCR: a mesma seleção do Meta+Shift+S, mas em
/// segundo plano, sem notificação e sem abrir o editor; o recorte vai direto para o arquivo
/// que vem depois de `--output`.
pub fn spectacle_ocr_args() -> [&'static str; 4] {
    ["--background", "--region", "--nonotify", "--output"]
}

/// Prazo para a pessoa escolher a área (a unidade do systemd morre um pouco antes).
const SPECTACLE_OCR_DEADLINE: Duration = Duration::from_secs(190);

/// Recorte para o OCR pelo Spectacle, fora do sandbox do daemon (`systemd-run --user
/// --wait`). O PNG vai para `$XDG_RUNTIME_DIR` (o daemon tem `PrivateTmp`), é lido com os
/// limites de [`read_png`] e apagado em seguida. `None` se não há Spectacle, `systemd-run`
/// ou `XDG_RUNTIME_DIR`: aí vale o portal.
fn spectacle_region_png() -> Option<Result<Vec<u8>, CaptureError>> {
    let path_var = std::env::var_os("PATH")?;
    let exe = crate::actions::find_in_path(&path_var, "spectacle")?;
    let systemd_run = crate::actions::find_in_path(&path_var, "systemd-run")?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let out = runtime.join(format!(
        "toolbox-ocr-{}-{}-{nonce}.png",
        std::process::id(),
        TOKEN.fetch_add(1, Ordering::Relaxed)
    ));
    std::thread::sleep(SPECTACLE_AFTER_CLICK);
    let mut command = crate::handy::quiet_command(&systemd_run.to_string_lossy());
    command
        .args(["--user", "--wait", "--collect", "--quiet"])
        .args(["-p", "RuntimeMaxSec=180", "--"])
        .arg(&exe)
        .args(spectacle_ocr_args())
        .arg(&out);
    let result = (|| {
        let mut child = command.spawn().map_err(|_| CaptureError::Unavailable)?;
        if crate::handy::wait_command(&mut child, SPECTACLE_OCR_DEADLINE).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CaptureError::Timeout);
        }
        match std::fs::symlink_metadata(&out) {
            // Esc na seleção: o Spectacle sai sem gravar nada.
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(CaptureError::Cancelled),
            _ => read_png(&out),
        }
    })();
    let _ = std::fs::remove_file(&out);
    Some(result)
}

fn screenshot(region: bool) -> Result<Vec<u8>, CaptureError> {
    let values = portal_request(region, false)?;
    let uri = values
        .get("uri")
        .and_then(|v| <&str>::try_from(v).ok())
        .ok_or(CaptureError::Unavailable)?;
    let path = local_uri(uri)?;
    let png = read_png(&path);
    // O portal (KDE) grava o PNG numa pasta temporária e não o apaga; lido, ele não serve
    // mais. Um portal que salve nas Imagens do usuário não tem o arquivo tocado.
    if is_disposable_temp(&path, &temp_roots(), std::env::var_os("HOME").as_deref())
        && std::fs::remove_file(&path).is_err()
    {
        tracing::debug!("temporário da captura não pôde ser apagado");
    }
    png
}

/// Pastas temporárias onde o PNG do portal pode ser apagado: `/tmp`, `$XDG_RUNTIME_DIR` e
/// `$XDG_CACHE_HOME` (ou `~/.cache`, o padrão da especificação XDG).
fn temp_roots() -> Vec<PathBuf> {
    let absolute = |p: PathBuf| p.is_absolute().then_some(p);
    let mut roots = vec![PathBuf::from("/tmp")];
    roots.extend(
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .and_then(absolute),
    );
    roots.extend(
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .and_then(absolute)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".cache"))
                    .and_then(absolute)
            }),
    );
    roots
}

/// `true` só para um PNG comum (não link) dentro de uma das `roots`, conferido com os
/// diretórios resolvidos (um link de pasta dentro de `/tmp` apontando para as Imagens não
/// passa). Raiz que seja `/`, a home ou uma pasta acima dela nunca vale.
fn is_disposable_temp(path: &Path, roots: &[PathBuf], home: Option<&std::ffi::OsStr>) -> bool {
    use std::path::Component;
    let plain = path.is_absolute()
        && path
            .components()
            .skip(1)
            .all(|c| matches!(c, Component::Normal(_)));
    let png = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if !plain || !png {
        return false;
    }
    let is_file = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file());
    let Some(parent) = path.parent().and_then(|p| std::fs::canonicalize(p).ok()) else {
        return false;
    };
    let home = home
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .map(|h| std::fs::canonicalize(&h).unwrap_or(h));
    is_file
        && roots.iter().any(|root| {
            let Ok(root) = std::fs::canonicalize(root) else {
                return false;
            };
            root.parent().is_some()
                && !home.as_ref().is_some_and(|h| h.starts_with(&root))
                && parent.starts_with(&root)
        })
}

/// Assina Response antes de invocar o método: respostas rápidas não se perdem.
fn portal_request(region: bool, color: bool) -> Result<HashMap<String, OwnedValue>, CaptureError> {
    async_io::block_on(async {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let connection = zbus::connection::Builder::session()
            .map_err(|_| CaptureError::Unavailable)?
            .method_timeout(Duration::from_secs(5))
            .build()
            .await
            .map_err(|_| CaptureError::Unavailable)?;
        let sender = connection
            .unique_name()
            .ok_or(CaptureError::Unavailable)?
            .as_str()
            .trim_start_matches(':')
            .replace('.', "_");
        let token = format!(
            "toolbox_{}_{}",
            std::process::id(),
            TOKEN.fetch_add(1, Ordering::Relaxed)
        );
        let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
        let request = zbus::Proxy::new(
            &connection,
            PORTAL,
            path.as_str(),
            "org.freedesktop.portal.Request",
        )
        .await
        .map_err(|_| CaptureError::Unavailable)?;
        let mut responses = request
            .receive_signal("Response")
            .await
            .map_err(|_| CaptureError::Unavailable)?;
        let portal = zbus::Proxy::new(
            &connection,
            PORTAL,
            "/org/freedesktop/portal/desktop",
            SCREENSHOT,
        )
        .await
        .map_err(|_| CaptureError::Unavailable)?;
        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("handle_token", Value::from(token.as_str()));
        if !color {
            options.insert("interactive", Value::from(region));
            options.insert("modal", Value::from(false));
            if portal.get_property::<u32>("version").await.unwrap_or(1) >= 3 {
                let target = if region { 4_u32 } else { 1_u32 };
                if portal
                    .get_property::<u32>("AvailableTargets")
                    .await
                    .unwrap_or(0)
                    & target
                    != 0
                {
                    options.insert("target", Value::from(target));
                }
            }
        }
        let handle: OwnedObjectPath = portal
            .call(
                if color { "PickColor" } else { "Screenshot" },
                &("", options),
            )
            .await
            .map_err(|_| CaptureError::Unavailable)?;
        if handle.as_str() != path {
            if let Ok(unexpected) = zbus::Proxy::new(
                &connection,
                PORTAL,
                handle.as_str(),
                "org.freedesktop.portal.Request",
            )
            .await
            {
                let _ = unexpected.call::<_, _, ()>("Close", &()).await;
            }
            return Err(CaptureError::Unavailable);
        }
        let message = futures_lite::future::race(async { responses.next().await }, async {
            async_io::Timer::after(deadline.saturating_duration_since(std::time::Instant::now()))
                .await;
            None
        })
        .await;
        let Some(message) = message else {
            let _ = request.call::<_, _, ()>("Close", &()).await;
            return Err(CaptureError::Timeout);
        };
        let (code, values): (u32, HashMap<String, OwnedValue>) = message
            .body()
            .deserialize()
            .map_err(|_| CaptureError::Unavailable)?;
        match code {
            0 => Ok(values),
            1 => Err(CaptureError::Cancelled),
            _ => Err(CaptureError::Unavailable),
        }
    })
}

/// Diagnóstico manual: abre um único diálogo e descarta o resultado, sem salvar nem
/// substituir o clipboard. Nunca é chamado automaticamente ou por teste unitário.
pub fn manual_portal_check(mode: &str) -> Result<(), CaptureError> {
    match mode {
        "region" => screenshot(true).map(|_| ()),
        "screen" => screenshot(false).map(|_| ()),
        "color" => portal_request(false, true).map(|_| ()),
        _ => Err(CaptureError::Unavailable),
    }
}

/// Cor do portal (canais de 0 a 1) em 8 bits por canal; fora da faixa satura nas pontas.
pub fn color_bytes(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|v| {
        if v.is_finite() {
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            0
        }
    })
}

pub fn format_color(rgb: [f64; 3], format: ColorFormat) -> Result<String, CaptureError> {
    if rgb
        .iter()
        .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
    {
        return Err(CaptureError::Unavailable);
    }
    let [r, g, b] = color_bytes(rgb);
    Ok(match format {
        ColorFormat::Hex => format!("#{r:02X}{g:02X}{b:02X}"),
        ColorFormat::Rgb => format!("rgb({r}, {g}, {b})"),
        ColorFormat::Hsl => {
            let [r, g, b] = rgb;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let delta = max - min;
            let light = (max + min) / 2.0;
            let saturation = if delta == 0.0 {
                0.0
            } else {
                delta / (1.0 - (2.0 * light - 1.0).abs())
            };
            let hue = if delta == 0.0 {
                0.0
            } else if max == r {
                ((g - b) / delta).rem_euclid(6.0) * 60.0
            } else if max == g {
                ((b - r) / delta + 2.0) * 60.0
            } else {
                ((r - g) / delta + 4.0) * 60.0
            };
            format!(
                "hsl({:.0}, {:.0}%, {:.0}%)",
                hue.round().rem_euclid(360.0),
                saturation * 100.0,
                light * 100.0
            )
        }
    })
}

fn local_uri(uri: &str) -> Result<PathBuf, CaptureError> {
    let raw = uri
        .strip_prefix("file://")
        .ok_or(CaptureError::InvalidImage)?;
    let raw = raw.strip_prefix("localhost").unwrap_or(raw);
    if !raw.starts_with('/') || raw.contains(['?', '#']) || raw.len() > 12_288 {
        return Err(CaptureError::InvalidImage);
    }
    let mut bytes = raw.bytes();
    let mut decoded = Vec::new();
    while let Some(b) = bytes.next() {
        let value = if b == b'%' {
            let a = bytes
                .next()
                .and_then(|c| (c as char).to_digit(16))
                .ok_or(CaptureError::InvalidImage)?;
            let b = bytes
                .next()
                .and_then(|c| (c as char).to_digit(16))
                .ok_or(CaptureError::InvalidImage)?;
            (a * 16 + b) as u8
        } else {
            b
        };
        if value == 0 {
            return Err(CaptureError::InvalidImage);
        }
        decoded.push(value);
    }
    String::from_utf8(decoded)
        .map(PathBuf::from)
        .map_err(|_| CaptureError::InvalidImage)
}
pub fn validate_png(data: &[u8]) -> Result<(), CaptureError> {
    if data.len() > MAX_PNG
        || data.len() < 33
        || !data.starts_with(b"\x89PNG\r\n\x1a\n")
        || data.get(12..16) != Some(b"IHDR")
    {
        return Err(CaptureError::InvalidImage);
    }
    let number = |at| {
        data.get(at..at + 4)
            .and_then(|s| <[u8; 4]>::try_from(s).ok())
            .map(u32::from_be_bytes)
            .unwrap_or(0)
    };
    let (w, h) = (number(16), number(20));
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS
    {
        return Err(CaptureError::InvalidImage);
    }
    Ok(())
}
fn read_png(path: &Path) -> Result<Vec<u8>, CaptureError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| CaptureError::InvalidImage)?;
    let meta = file.metadata().map_err(|_| CaptureError::InvalidImage)?;
    if !meta.is_file() || meta.len() > MAX_PNG as u64 {
        return Err(CaptureError::InvalidImage);
    }
    let mut bytes = Vec::new();
    file.take(MAX_PNG as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CaptureError::InvalidImage)?;
    validate_png(&bytes)?;
    Ok(bytes)
}
fn encode_png(png: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(png)
}

/// Subpasta da pasta de imagens ([`pictures_dir`]) onde as imagens fixadas são salvas (criada
/// sob demanda no auxiliar isolado).
pub(crate) const PIN_SAVE_SUBDIR: &str = "ToolBox";

/// A pasta de imagens do usuário: `$XDG_PICTURES_DIR`, senão a linha `XDG_PICTURES_DIR` do
/// `user-dirs.dirs` (`$XDG_CONFIG_HOME`, padrão `~/.config`), senão `~/Pictures`. Num sistema em
/// português o `xdg-user-dirs` aponta para `~/Imagens`; em inglês, para `~/Pictures`.
pub fn pictures_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let env = std::env::var("XDG_PICTURES_DIR").ok();
    let dirs = std::fs::read_to_string(config.join("user-dirs.dirs")).ok();
    Some(pictures_dir_from(&home, env.as_deref(), dirs.as_deref()))
}

fn pictures_dir_from(home: &Path, env: Option<&str>, user_dirs: Option<&str>) -> PathBuf {
    // Só `$HOME/…` ou caminho absoluto, sem `..`; `$HOME` sozinho desliga a pasta.
    let valid = |path: PathBuf| {
        (path.is_absolute()
            && path != home
            && !path
                .components()
                .any(|c| c == std::path::Component::ParentDir))
        .then_some(path)
    };
    let expand = |value: &str| {
        let path = match value.strip_prefix("$HOME") {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                home.join(rest.trim_start_matches('/'))
            }
            Some(_) => return None,
            None => PathBuf::from(value),
        };
        valid(path)
    };
    let from_file = || {
        user_dirs?.lines().find_map(|line| {
            let value = line.trim().strip_prefix("XDG_PICTURES_DIR=")?;
            expand(value.trim().strip_prefix('"')?.strip_suffix('"')?)
        })
    };
    env.filter(|v| !v.is_empty())
        .and_then(expand)
        .or_else(from_file)
        .unwrap_or_else(|| home.join("Pictures"))
}

/// Salva um PNG fixado em `<pasta de imagens>/ToolBox/` pelo auxiliar isolado (sem
/// sobrescrever).
pub(crate) fn save_pin_png(png: &[u8]) -> Result<String, CaptureError> {
    validate_png(png)?;
    let directory = pictures_dir()
        .ok_or(CaptureError::Save)?
        .join(PIN_SAVE_SUBDIR);
    run_helper(HelperRequest {
        op: HelperOp::Save,
        png: encode_png(png),
        directory: Some(directory.to_string_lossy().into_owned()),
        language: "auto".into(),
    })
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum HelperOp {
    Save,
    Ocr,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct HelperRequest {
    pub op: HelperOp,
    pub png: String,
    pub directory: Option<String>,
    pub language: String,
}

/// Roda o pedido no auxiliar isolado ([`crate::isolated`]): escreve na pasta de imagens sem
/// herdar o ProtectSystem=strict do daemon, e o Tesseract só interpreta pixels lá dentro.
pub(crate) fn run_helper(request: HelperRequest) -> Result<String, CaptureError> {
    let data = serde_json::to_vec(&request).map_err(|_| CaptureError::Save)?;
    let crate::isolated::Helper {
        mut child,
        by_systemd,
    } = crate::isolated::spawn(WORKER_MODE, "capture")
        .map_err(|message| CaptureError::Ocr(message.into()))?;
    let result = (|| {
        let mut input = child.stdin.take().ok_or(CaptureError::Save)?;
        // A escrita também roda enquanto o prazo do filho é observado: um gerenciador
        // travado não prende o coordenador tentando encher o pipe de uma imagem grande.
        let writer = std::thread::Builder::new()
            .name("capture-request".into())
            .spawn(move || input.write_all(&data))
            .map_err(|_| CaptureError::Save)?;
        let stdout = child.stdout.take().ok_or(CaptureError::Save)?;
        let read = std::thread::Builder::new()
            .name("capture-reply".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                stdout
                    .take(MAX_REPLY + 1)
                    .read_to_end(&mut bytes)
                    .map(|_| bytes)
            })
            .map_err(|_| CaptureError::Save)?;
        let status = crate::handy::wait_command(&mut child, Duration::from_secs(60));
        let success = matches!(&status, Ok(s) if s.success());
        if !success {
            crate::isolated::abort(&mut child);
        }
        // Morto o grupo, os pipes fecham e as duas threads terminam.
        let sent = writer.join().map_err(|_| CaptureError::Save)?;
        let bytes = read
            .join()
            .map_err(|_| CaptureError::Save)?
            .map_err(|_| CaptureError::Save)?;
        let body = crate::isolated::strip_hello(&bytes, HELLO, by_systemd)
            .map_err(|message| CaptureError::Ocr(message.into()))?;
        if matches!(status, Err(ref e) if e.kind() == io::ErrorKind::TimedOut) {
            return Err(CaptureError::Timeout);
        }
        if !success {
            return Err(CaptureError::Ocr(
                "auxiliar de captura recusou: limite de memória/CPU/prazo ou imagem inválida"
                    .into(),
            ));
        }
        sent.map_err(|_| CaptureError::Save)?;
        if bytes.len() as u64 > MAX_REPLY {
            return Err(CaptureError::Save);
        }
        serde_json::from_slice::<Result<String, String>>(body)
            .map_err(|_| CaptureError::Save)?
            .map_err(CaptureError::Ocr)
    })();
    if result.is_err() {
        crate::isolated::abort(&mut child);
    }
    result
}

/// Modo privado do binário, sem iniciar daemon/compositor nem abrir diálogos.
pub fn child_entry() -> std::process::ExitCode {
    if crate::isolated::enter_child(HELLO, 1024 * 1024 * 1024, MAX_PNG as u64).is_err() {
        return std::process::ExitCode::FAILURE;
    }
    let result = (|| -> Result<String, String> {
        let mut input = Vec::new();
        io::stdin()
            .take((MAX_PNG * 2) as u64 + 1)
            .read_to_end(&mut input)
            .map_err(|_| "pedido ilegível")?;
        if input.len() > MAX_PNG * 2 {
            return Err("pedido muito grande".into());
        }
        let request: HelperRequest =
            serde_json::from_slice(&input).map_err(|_| "pedido inválido")?;
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD
            .decode(request.png)
            .map_err(|_| "PNG inválido")?;
        validate_png(&png).map_err(|_| "PNG excede os limites")?;
        match request.op {
            HelperOp::Save => save_png(&png, request.directory.as_deref()),
            HelperOp::Ocr => crate::ocr::local(&png, &request.language),
        }
    })();
    let mut stdout = io::stdout().lock();
    if serde_json::to_writer(&mut stdout, &result).is_ok() && stdout.flush().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
fn save_png(png: &[u8], directory: Option<&str>) -> Result<String, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME indisponível")?;
    let directory = match directory {
        None => pictures_dir().ok_or("HOME indisponível")?,
        Some(p) if p.starts_with("~/") => home.join(&p[2..]),
        Some(p) => PathBuf::from(p),
    };
    if !directory.is_absolute() {
        return Err("pasta de captura deve ser absoluta".into());
    }
    std::fs::create_dir_all(&directory).map_err(|_| "pasta de captura sem permissão")?;
    // Sobras de um auxiliar morto no meio da gravação (prazo, memória) somem depois de 1 h.
    crate::file_tools::sweep_partials(&[directory.join("captura")]);
    let mut temp = tempfile::Builder::new()
        .prefix(crate::isolated::PARTIAL_PREFIX)
        .tempfile_in(&directory)
        .map_err(|_| "não foi possível criar captura")?;
    temp.write_all(png).map_err(|_| "falha ao salvar captura")?;
    temp.as_file()
        .sync_all()
        .map_err(|_| "falha ao concluir captura")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for n in 0..10000 {
        let path = directory.join(format!("captura-{stamp}-{n}.png"));
        match temp.persist_noclobber(&path) {
            Ok(_) => return Ok(directory.to_string_lossy().into_owned()),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.file,
            Err(_) => return Err("não foi possível publicar captura".into()),
        }
    }
    Err("nomes de captura esgotados".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spectacle_always_opens_a_new_selection() {
        assert_eq!(spectacle_args(true), ["--region", "--new-instance"]);
        // OCR: mesma seleção, sem editor, direto para o arquivo.
        assert_eq!(
            spectacle_ocr_args(),
            ["--background", "--region", "--nonotify", "--output"]
        );
        assert_eq!(spectacle_args(false), ["--current", "--new-instance"]);
    }

    #[test]
    fn colors_and_bad_components() {
        assert_eq!(
            format_color([1., 0., 0.], ColorFormat::Hex).expect("cor"),
            "#FF0000"
        );
        assert_eq!(
            format_color([0., 1., 0.], ColorFormat::Hsl).expect("cor"),
            "hsl(120, 100%, 50%)"
        );
        assert_eq!(
            format_color([0.5, 0.5, 0.5], ColorFormat::Rgb).expect("cor"),
            "rgb(128, 128, 128)"
        );
        assert!(format_color([f64::NAN, 0., 0.], ColorFormat::Hex).is_err());
        assert!(format_color([2., 0., 0.], ColorFormat::Hex).is_err());
    }
    #[test]
    fn swatch_bytes_match_the_copied_code() {
        let rgb = [
            0x3D as f64 / 255.0,
            0xAE as f64 / 255.0,
            0xE9 as f64 / 255.0,
        ];
        assert_eq!(color_bytes(rgb), [0x3D, 0xAE, 0xE9]);
        assert_eq!(format_color(rgb, ColorFormat::Hex).expect("cor"), "#3DAEE9");
        // Fora da faixa satura, sem pânico nem estouro.
        assert_eq!(color_bytes([f64::NAN, 2.0, -1.0]), [0, 255, 0]);
    }
    #[test]
    fn local_uri_decodes_and_rejects_remote_or_nul() {
        assert_eq!(
            local_uri("file:///tmp/a%20b.png").expect("URI"),
            PathBuf::from("/tmp/a b.png")
        );
        for uri in [
            "https://x",
            "file://remote/a.png",
            "file:///tmp/%00",
            "file:///tmp/%ff",
        ] {
            assert!(local_uri(uri).is_err());
        }
    }
    #[test]
    fn only_temporary_portal_files_are_deleted() {
        let tmp = tempfile::tempdir().expect("temporária");
        let home = tempfile::tempdir().expect("home falsa");
        let pictures = home.path().join("Imagens");
        std::fs::create_dir(&pictures).expect("Imagens");
        let roots = [tmp.path().to_path_buf()];
        let home_os = Some(home.path().as_os_str());
        let touch = |p: &Path| std::fs::write(p, b"x").expect("arquivo");

        let shot = tmp.path().join("Screenshot_1.PNG");
        touch(&shot);
        assert!(is_disposable_temp(&shot, &roots, home_os));
        let nested = tmp.path().join("portal");
        std::fs::create_dir(&nested).expect("subpasta");
        touch(&nested.join("a.png"));
        assert!(is_disposable_temp(&nested.join("a.png"), &roots, home_os));

        // Nas Imagens, fora das raízes, sem extensão PNG, com `..` ou inexistente: nunca.
        let kept = pictures.join("Screenshot_1.png");
        touch(&kept);
        assert!(!is_disposable_temp(&kept, &roots, home_os));
        let text = tmp.path().join("nota.txt");
        touch(&text);
        assert!(!is_disposable_temp(&text, &roots, home_os));
        let dotdot = nested.join("..").join("Screenshot_1.PNG");
        assert!(!is_disposable_temp(&dotdot, &roots, home_os));
        assert!(!is_disposable_temp(
            &tmp.path().join("sumiu.png"),
            &roots,
            home_os
        ));
        assert!(!is_disposable_temp(Path::new("rel.png"), &roots, home_os));

        // Pasta-link dentro da temporária apontando para as Imagens: resolvida, fica fora.
        let sneaky = tmp.path().join("atalho");
        std::os::unix::fs::symlink(&pictures, &sneaky).expect("link");
        assert!(!is_disposable_temp(
            &sneaky.join("Screenshot_1.png"),
            &roots,
            home_os
        ));
        // O próprio PNG como link: o alvo nunca é apagado.
        let link = tmp.path().join("link.png");
        std::os::unix::fs::symlink(&kept, &link).expect("link");
        assert!(!is_disposable_temp(&link, &roots, home_os));

        // Raiz que contém a home (XDG_CACHE_HOME=$HOME, ou `/`) não vale.
        let in_home = home.path().join("x.png");
        touch(&in_home);
        assert!(!is_disposable_temp(
            &in_home,
            &[home.path().to_path_buf()],
            home_os
        ));
        assert!(!is_disposable_temp(&kept, &[PathBuf::from("/")], None));
        assert!(kept.exists() && in_home.exists());
    }
    fn own_png() -> Vec<u8> {
        let mut png = Vec::new();
        {
            let encoder = png::Encoder::new(&mut png, 1, 1);
            let mut writer = encoder.write_header().expect("PNG");
            writer.write_image_data(&[0]).expect("pixel");
        }
        png
    }
    #[test]
    fn png_limits_and_exclusive_save_use_only_own_files() {
        let mut png = own_png();
        validate_png(&png).expect("PNG");
        let dir = tempfile::tempdir().expect("pasta");
        save_png(&png, dir.path().to_str()).expect("salvar");
        save_png(&png, dir.path().to_str()).expect("salvar outra");
        assert_eq!(std::fs::read_dir(dir.path()).expect("ler").count(), 2);
        // Fronteira de pixels: 8K e 5000 × 8000 = 40 MP passam; um pixel a mais, não.
        let mut sized = |w: u32, h: u32| {
            png[16..20].copy_from_slice(&w.to_be_bytes());
            png[20..24].copy_from_slice(&h.to_be_bytes());
            validate_png(&png)
        };
        assert!(sized(7680, 4320).is_ok());
        assert!(sized(5000, 8000).is_ok());
        assert!(sized(5000, 8001).is_err());
        assert!(sized(16384, 2441).is_ok());
        assert!(sized(16385, 1).is_err());
        assert!(sized(1, 16385).is_err());
        assert!(sized(0, 1).is_err());
        png[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(validate_png(&png).is_err());
        assert!(validate_png(b"corrompido").is_err());
    }

    #[test]
    fn pictures_dir_follows_xdg_user_dirs() {
        let home = Path::new("/home/ana");
        let dirs = "# gerado pelo xdg-user-dirs-update\nXDG_DESKTOP_DIR=\"$HOME/Área de trabalho\"\n\
                    XDG_PICTURES_DIR=\"$HOME/Imagens\"\n";
        assert_eq!(
            pictures_dir_from(home, None, Some(dirs)),
            home.join("Imagens")
        );
        let english = "XDG_PICTURES_DIR=\"$HOME/Pictures\"";
        assert_eq!(
            pictures_dir_from(home, None, Some(english)),
            home.join("Pictures")
        );
        let absolute = "XDG_PICTURES_DIR=\"/dados/fotos\"";
        assert_eq!(
            pictures_dir_from(home, None, Some(absolute)),
            PathBuf::from("/dados/fotos")
        );
        // A variável de ambiente vence o arquivo.
        assert_eq!(
            pictures_dir_from(home, Some("/mnt/capturas"), Some(dirs)),
            PathBuf::from("/mnt/capturas")
        );
    }

    #[test]
    fn pictures_dir_falls_back_to_pictures_in_home() {
        let home = Path::new("/home/ana");
        assert_eq!(pictures_dir_from(home, None, None), home.join("Pictures"));
        // `$HOME` sozinho desliga a pasta (especificação do xdg-user-dirs); relativo é inválido.
        for invalid in [
            "XDG_PICTURES_DIR=\"$HOME\"",
            "XDG_PICTURES_DIR=\"$HOME/\"",
            "XDG_PICTURES_DIR=\"fotos\"",
            "XDG_PICTURES_DIR=\"$HOME/../etc\"",
        ] {
            assert_eq!(
                pictures_dir_from(home, None, Some(invalid)),
                home.join("Pictures"),
                "{invalid}"
            );
        }
        assert_eq!(
            pictures_dir_from(home, Some(""), None),
            home.join("Pictures")
        );
    }

    #[test]
    fn pin_save_dir_and_eviction_notice_match_contract() {
        use crate::pin::PinEviction;
        assert_eq!(PIN_SAVE_SUBDIR, "ToolBox");
        assert!(pin_outcome_message(PinEviction::LimitReached).contains("8"));
        let mem_msg = pin_outcome_message(PinEviction::MemoryBudget);
        assert!(mem_msg.contains("memória") && !mem_msg.contains("8"));
        assert!(!pin_outcome_message(PinEviction::None).contains("8"));
        // Salvar numa subpasta nova (como `Imagens/ToolBox`) cria a pasta sem sobrescrever.
        let dir = tempfile::tempdir().expect("pasta");
        let nested = dir.path().join("Imagens").join("ToolBox");
        let png = own_png();
        save_png(&png, nested.to_str()).expect("salva 1");
        save_png(&png, nested.to_str()).expect("salva 2");
        assert_eq!(std::fs::read_dir(&nested).expect("ler").count(), 2);
    }

    #[test]
    fn pin_error_maps_to_matching_capture_error() {
        use crate::pin::PinError;
        assert_eq!(
            map_pin_error(PinError::InvalidImage("corrompido".into())),
            CaptureError::InvalidImage
        );
        assert_eq!(map_pin_error(PinError::Timeout), CaptureError::Timeout);
        assert_eq!(
            map_pin_error(PinError::Unavailable),
            CaptureError::Unavailable
        );
    }

    #[test]
    fn ask_screen_only_reports_failures() {
        assert!(speaks_for_itself(&Ok(CaptureOutcome::text(""))));
        assert!(speaks_for_itself(&Err(CaptureError::Cancelled)));
        assert!(!speaks_for_itself(&Err(CaptureError::Unavailable)));
        assert!(!speaks_for_itself(&Err(CaptureError::InvalidImage)));
    }
}
