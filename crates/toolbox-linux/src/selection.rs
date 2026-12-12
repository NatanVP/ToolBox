//! Texto selecionado: ler e substituir (Fase 3, Task 1).
//!
//! As ferramentas de texto (IA e sem IA) agem sobre o que a pessoa selecionou. Este módulo
//! não conhece nenhuma ferramenta: [`transform_selection`] lê a seleção, chama a função de
//! transformação e cola o resultado no lugar, sem nunca perder o clipboard do usuário.
//!
//! **Leitura** ([`read_selection`]):
//! 1. App ativo conhecido e que não é terminal: Ctrl+C pelo teclado virtual, o texto lido do
//!    clipboard e o clipboard anterior **restaurado** logo em seguida. Com uma senha no
//!    clipboard a cópia nem é tentada. Se o anterior não puder ser guardado por outro motivo
//!    (grande demais, sem resposta), a cópia segue e a pessoa é avisada de que ele não volta.
//!    O texto copiado entra no histórico como qualquer Ctrl+C.
//! 2. Terminal ou app desconhecido: a seleção primária do Wayland (PRIMARY), lida por
//!    `ext_data_control_v1` numa conexão avulsa.
//!
//! **Substituição** ([`replace_selection`]): salva o clipboard ([`restorable_mimes`]), avisa o histórico de que o texto novo é transitório, oferece o
//! texto, manda Ctrl+V (Ctrl+Shift+V num terminal, com o texto numa linha só e sem sequências
//! de escape) e, depois de [`RESTORE_DELAY`], devolve o clipboard salvo. Se nesse meio-tempo o
//! clipboard já tem outra coisa (o usuário copiou algo), ele fica como está. Clipboard vazio
//! antes: não há o que devolver, e o resultado fica no clipboard.
//!
//! **PRIMARY consumida:** depois de uma substituição, a PRIMARY é esvaziada
//! ([`SelectionPort::clear_primary`]). O texto colado não fica selecionado, mas a PRIMARY
//! continuaria com o texto antigo, e a ferramenta seguinte o colaria de novo no cursor
//! (duplicando texto). Assim, a próxima ação só age sobre uma seleção nova; selecionar de novo
//! o mesmo texto volta a preencher a PRIMARY. A limpeza só acontece se a PRIMARY ainda é a
//! seleção lida: se o usuário selecionou outra coisa durante a colagem (o contador de trocas da
//! PRIMARY andou e o texto dela já é outro), a seleção nova fica.
//!
//! **Limitações conhecidas**: num terminal ou app desconhecido, a PRIMARY ainda pode ser de
//! uma seleção desfeita pelo próprio usuário (clicar fora não a esvazia na maioria dos apps); aí
//! o Ctrl+V insere o resultado no cursor em vez de substituir (nada é apagado, Ctrl+Z desfaz).
//! Formatos que o app só gera sob pedido e as alternativas de imagem não voltam na restauração.
//!
//! Logs: só tamanhos, contagens e tipos de erro; nunca o texto selecionado, o clipboard, os
//! MIME de conteúdo do usuário nem o `app_id`.

use std::fs::File;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use toolbox_core::rewrite::{AppKind, sanitize_output};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
};

use crate::clipboard::{ClipboardMonitor, SelectionContent};
use crate::keyboard::KeySink;
use crate::sys;

/// Maior seleção lida (1 MiB): as ferramentas de texto não trabalham com mais que isso.
pub const MAX_SELECTION_BYTES: usize = 1024 * 1024;
/// Espera entre o Ctrl+V e a restauração do clipboard: o app lê o clipboard de forma
/// assíncrona depois do atalho, e restaurar antes colaria o conteúdo antigo.
pub const RESTORE_DELAY: Duration = Duration::from_millis(600);
/// Esperas pela cópia do Ctrl+C (no total, 1 s; para assim que o texto chega). Um navegador
/// ocupado demora centenas de ms para publicar a cópia.
const COPY_WAITS: [Duration; 5] = [
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(150),
    Duration::from_millis(300),
    Duration::from_millis(400),
];
/// Prazo de uma leitura avulsa inteira (todos os MIME).
const READ_DEADLINE: Duration = Duration::from_secs(3);
/// Espera máxima pela confirmação do `set_selection`.
const OFFER_WAIT: Duration = Duration::from_secs(2);
/// Prazo para guardar o clipboard: o usuário está esperando a ferramenta agir.
const SNAPSHOT_DEADLINE: Duration = Duration::from_millis(800);
/// Prazo de cada formato além do principal; sem resposta, ele fica de fora.
const SNAPSHOT_EXTRA_WAIT: Duration = Duration::from_millis(200);
/// Formatos que não são texto puro nem imagem, mas fazem falta na restauração.
const KEPT_MIMES: [&str; 4] = [
    "text/html",
    "text/uri-list",
    "application/x-kde-cutselection",
    "x-special/gnome-copied-files",
];
/// Limites do clipboard salvo para a restauração.
const MAX_PART_BYTES: usize = 10 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 24 * 1024 * 1024;

const HINT_MIME: &str = "x-kde-passwordManagerHint";
const MAX_HINT_BYTES: usize = 64;
/// MIME de texto, na ordem de preferência.
const TEXT_MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

// ================================================================================ tipos

/// Cópia do clipboard CLIPBOARD para restaurar depois: cada MIME com os seus bytes. Vazia =
/// não havia clipboard.
#[derive(Clone, PartialEq, Eq, Default, Hash)]
pub struct ClipSnapshot {
    parts: Vec<(String, Arc<[u8]>)>,
}

impl std::fmt::Debug for ClipSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Nunca o conteúdo nem os MIME: só contagem e tamanho.
        f.debug_struct("ClipSnapshot")
            .field("parts", &self.parts.len())
            .field("bytes", &self.bytes())
            .finish()
    }
}

impl ClipSnapshot {
    pub fn from_parts(parts: Vec<(String, Arc<[u8]>)>) -> Self {
        Self { parts }
    }

    /// Só texto, com os aliases de sempre (testes e restaurações simples).
    pub fn text_only(text: &str) -> Self {
        let data: Arc<[u8]> = Arc::from(text.as_bytes());
        Self::from_parts(
            crate::clipboard::TEXT_OFFER_MIMES
                .iter()
                .map(|m| ((*m).to_owned(), Arc::clone(&data)))
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Para oferecer de volta; `None` se não havia nada.
    pub fn into_content(self) -> Option<crate::clipboard::SelectionContent> {
        (!self.parts.is_empty()).then(|| crate::clipboard::SelectionContent::from_parts(self.parts))
    }

    pub fn bytes(&self) -> usize {
        self.parts.iter().map(|(_, d)| d.len()).sum()
    }

    /// O texto do clipboard, se houver um MIME de texto em UTF-8 válido.
    pub fn text(&self) -> Option<&str> {
        TEXT_MIMES.iter().find_map(|want| {
            self.parts
                .iter()
                .find(|(m, _)| m == want)
                .and_then(|(_, d)| std::str::from_utf8(d).ok())
        })
    }

    /// O conteúdo a oferecer de novo.
    pub fn content(&self) -> SelectionContent {
        SelectionContent::from_parts(self.parts.clone())
    }
}

/// Identidade da seleção no momento de uma oferta. Guarda só um hash com chave
/// efêmera e o contador de trocas, que também detecta se os mesmos bytes voltaram.
#[derive(Debug)]
pub struct ClipboardStamp {
    key: RandomState,
    digest: u64,
    changes: Option<u64>,
}

impl ClipboardStamp {
    pub fn capture(monitor: &ClipboardMonitor) -> Result<Self, SelectionError> {
        let changes = monitor.selection_changes();
        let snapshot = snapshot_from(monitor.own_content(), || OneShot::open(Which::Clipboard))
            .map_err(SelectionError::ClipboardNotSaved)?;
        if monitor.selection_changes() != changes {
            return Err(SelectionError::ClipboardChanged);
        }
        Ok(Self::from_snapshot(&snapshot, Some(changes)))
    }

    pub fn from_snapshot(snapshot: &ClipSnapshot, changes: Option<u64>) -> Self {
        let key = RandomState::new();
        let digest = key.hash_one(snapshot);
        Self {
            key,
            digest,
            changes,
        }
    }

    fn matches(&self, snapshot: &ClipSnapshot, changes: Option<u64>) -> bool {
        self.changes == changes && self.digest == self.key.hash_one(snapshot)
    }
}

/// Por que o clipboard atual não pôde ser salvo. Só o segredo impede a ferramenta; nos outros
/// casos ela segue e avisa que o clipboard anterior não volta ([`SelectionPort::clipboard_lost`]).
#[derive(Debug)]
pub enum SnapshotError {
    /// A origem marcou o conteúdo como segredo (`x-kde-passwordManagerHint`): não é lido.
    Secret,
    /// O formato principal passa de [`MAX_PART_BYTES`].
    TooLarge,
    /// Compositor sem `ext_data_control`, origem sem resposta no prazo ou falha de E/S.
    Unavailable(io::Error),
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotError::Secret => f.write_str("o clipboard atual é um segredo"),
            SnapshotError::TooLarge => f.write_str("o clipboard atual é grande demais"),
            SnapshotError::Unavailable(e) => write!(f, "clipboard ilegível ({:?})", e.kind()),
        }
    }
}

/// O que o fluxo de seleção precisa do sistema. O real é [`WaylandPort`]; os testes usam um
/// falso, sem compositor.
pub trait SelectionPort {
    /// Texto da seleção primária (PRIMARY), se houver.
    fn primary_text(&self) -> io::Result<Option<String>>;
    /// Texto do clipboard CLIPBOARD agora (sem ler segredos).
    fn clipboard_text(&self) -> io::Result<Option<String>>;
    /// Cópia inteira do clipboard, para restaurar.
    fn snapshot_clipboard(&self) -> Result<ClipSnapshot, SnapshotError>;
    /// Torna o ToolBox dono do clipboard com `content` (espera o compositor confirmar).
    fn offer_clipboard(&self, content: SelectionContent) -> io::Result<()>;
    /// Esvazia a PRIMARY (espera o compositor confirmar): a seleção já foi usada.
    fn clear_primary(&self) -> io::Result<()>;
    /// Contador de trocas da seleção CLIPBOARD (cada cópia soma um, mesmo com o texto igual ao
    /// anterior). `None`: não se sabe; a reserva por Ctrl+C só aceita um texto diferente.
    fn clipboard_changes(&self) -> Option<u64> {
        None
    }
    /// Contador de trocas da PRIMARY (cada seleção nova ou esvaziamento soma um). `None`: não
    /// se sabe; a limpeza depois da colagem confere o texto da PRIMARY.
    fn primary_changes(&self) -> Option<u64> {
        None
    }
    /// Atalho pelo teclado virtual (`ctrl+v`...).
    fn send_combo(&self, combo: &str) -> io::Result<()>;
    /// Espera o teclado sair das janelas do ToolBox. `false`: o foco não saiu a tempo.
    /// Quem conhece o app de destino ainda precisa conferir `active_app`.
    fn wait_focus(&self) -> bool {
        true
    }
    /// Espera (o real dorme; o falso só registra).
    fn wait(&self, duration: Duration);
    /// Avisa o histórico de clipboard: estes textos vão passar pelo clipboard sem ser cópias
    /// do usuário (como no ditado).
    fn expect_transient(&self, texts: &[&str]);
    /// `app_id` da janela ativa agora (nunca o título).
    fn active_app(&self) -> Option<String>;
    /// O clipboard anterior não pôde ser guardado e foi sobrescrito: avisar a pessoa.
    fn clipboard_lost(&self) {}
}

/// De onde veio a seleção.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Primary,
    /// Reserva: Ctrl+C e o clipboard restaurado.
    Copy,
}

/// Texto selecionado e a janela onde estava.
#[derive(Clone, PartialEq, Eq)]
pub struct Selected {
    pub text: String,
    pub source: Source,
    /// `app_id` da janela ativa na leitura.
    pub app: Option<String>,
}

impl std::fmt::Debug for Selected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selected")
            .field("bytes", &self.text.len())
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

/// Falhas do fluxo de seleção. Nenhuma carrega conteúdo.
#[derive(Debug)]
pub enum SelectionError {
    /// Nada selecionado (nem PRIMARY nem cópia).
    NoSelection,
    /// Seleção acima de [`MAX_SELECTION_BYTES`].
    TooLarge,
    /// O resultado ficou vazio: substituir apagaria a seleção.
    EmptyResult,
    /// O clipboard atual não pôde ser salvo: nada foi tocado.
    ClipboardNotSaved(SnapshotError),
    /// A janela ativa mudou entre a leitura e a colagem: nada foi colado.
    FocusChanged,
    /// O clipboard mudou depois de a pílula oferecer a ação.
    ClipboardChanged,
    /// Teclado virtual ou compositor falharam (o clipboard anterior foi devolvido, se deu).
    Io(io::Error),
    /// O texto foi colado, mas o clipboard anterior não voltou.
    RestoreFailed(io::Error),
}

impl SelectionError {
    /// Aviso curto para a bandeja.
    pub fn user_message(&self) -> &'static str {
        match self {
            SelectionError::NoSelection => "Selecione um texto primeiro",
            SelectionError::TooLarge => "Seleção grande demais; nada foi substituído",
            SelectionError::EmptyResult => "O resultado ficou vazio; nada foi substituído",
            SelectionError::ClipboardNotSaved(SnapshotError::Secret) => {
                "O clipboard atual é uma senha; nada foi substituído"
            }
            SelectionError::ClipboardNotSaved(_) => {
                "Não deu para guardar o clipboard atual; nada foi substituído"
            }
            SelectionError::FocusChanged => "A janela mudou; nada foi substituído",
            SelectionError::ClipboardChanged => "O clipboard mudou. Não colei o original",
            SelectionError::Io(_) => "Falha ao ler ou colar a seleção",
            SelectionError::RestoreFailed(_) => {
                "Texto substituído, mas o clipboard anterior não voltou"
            }
        }
    }
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SelectionError::ClipboardNotSaved(e) => write!(f, "clipboard não salvo: {e}"),
            SelectionError::ClipboardChanged => f.write_str(self.user_message()),
            SelectionError::Io(e) => write!(f, "E/S: {:?}", e.kind()),
            SelectionError::RestoreFailed(e) => write!(f, "restauração: {:?}", e.kind()),
            other => f.write_str(other.user_message()),
        }
    }
}

impl std::error::Error for SelectionError {}

/// Resultado de [`transform_selection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transformed {
    /// O resultado foi colado no lugar da seleção.
    Replaced,
    /// O resultado é igual à seleção: nada foi colado.
    Unchanged,
}

/// Falha de [`transform_selection`]: na seleção, ou na transformação (`E`, do chamador).
#[derive(Debug)]
pub enum TransformError<E> {
    Selection(SelectionError),
    Transform(E),
}

// ================================================================================ fluxo

/// Atalho da leitura por cópia. Só fora de terminal: num terminal, Ctrl+C é SIGINT e
/// a cópia nem roda (ver [`read_selection`]).
const COPY_COMBO: &str = "ctrl+c";

/// Atalho de colar no app ativo.
pub fn paste_combo(terminal: bool) -> &'static str {
    if terminal { "ctrl+shift+v" } else { "ctrl+v" }
}

/// Lê o texto selecionado agora. Sem nada selecionado: [`SelectionError::NoSelection`].
/// `terminal`: o app ativo é um terminal.
///
/// Com um app ativo **conhecido** (`active_app` com `app_id`) e que **não** é terminal, vale o
/// que o próprio app copia: um Ctrl+C sintético, com o clipboard anterior restaurado. A PRIMARY
/// não serve aqui: editores web selecionam sem atualizá-la, e ela segue com um texto antigo.
/// Se a cópia não traz texto novo, é `NoSelection`; nunca a PRIMARY nem o clipboard velho.
///
/// A PRIMARY só é lida onde o Ctrl+C não pode ser mandado:
/// - num terminal, Ctrl+C sem seleção é SIGINT no processo em execução;
/// - sem `app_id` (ponte do KWin fora), não dá para saber se o app ativo é um terminal.
///
/// Limite conhecido: terminais embutidos (o do VS Code, o painel de terminal do Kate ou do
/// Dolphin) não aparecem no `app_id`, que é o do editor. Neles o Ctrl+C roda; e, sem seleção,
/// alguns editores copiam a linha inteira (o resultado entra como texto novo no cursor; Ctrl+Z
/// desfaz).
pub fn read_selection<P: SelectionPort + ?Sized>(
    port: &P,
    terminal: bool,
) -> Result<Selected, SelectionError> {
    let app = port.active_app();
    let (text, source) = if terminal || app.is_none() {
        match port.primary_text() {
            Ok(Some(text)) if !text.trim().is_empty() => (text, Source::Primary),
            other => {
                if let Err(e) = other {
                    tracing::debug!(kind = ?e.kind(), "PRIMARY ilegível");
                }
                tracing::debug!(terminal, "sem PRIMARY; cópia não usada aqui");
                return Err(SelectionError::NoSelection);
            }
        }
    } else {
        (copy_selection(port)?, Source::Copy)
    };
    within_limit(text).map(|text| Selected { text, source, app })
}

fn within_limit(text: String) -> Result<String, SelectionError> {
    if text.len() > MAX_SELECTION_BYTES {
        Err(SelectionError::TooLarge)
    } else {
        Ok(text)
    }
}

/// Ctrl+C, lê o clipboard e devolve o anterior.
fn copy_selection<P: SelectionPort + ?Sized>(port: &P) -> Result<String, SelectionError> {
    let snapshot = save_clipboard(port)?;
    let before = snapshot.as_ref().and_then(ClipSnapshot::text);
    let changes = port.clipboard_changes();
    if !port.wait_focus() {
        return Err(SelectionError::FocusChanged);
    }
    port.send_combo(COPY_COMBO).map_err(SelectionError::Io)?;
    let mut copied = None;
    for wait in COPY_WAITS {
        port.wait(wait);
        // A cópia rendeu se o texto mudou, ou se o clipboard trocou de oferta com o mesmo texto
        // (o usuário selecionou o que já estava no clipboard, como o número que "Agora (Unix)"
        // acabou de colar). Só o texto não distingue esse caso de "nada selecionado".
        let recopied = changes.is_some() && port.clipboard_changes() != changes;
        match port.clipboard_text() {
            Ok(Some(text))
                // Sem o clipboard anterior para comparar, só uma troca prova a cópia.
                if !text.trim().is_empty()
                    && (recopied || (snapshot.is_some() && Some(text.as_str()) != before)) =>
            {
                copied = Some(text);
                break;
            }
            Ok(_) => {}
            Err(e) => tracing::debug!(kind = ?e.kind(), "clipboard ilegível após a cópia"),
        }
    }
    let Some(copied) = copied else {
        // Sem texto novo: nada selecionado, ou o Ctrl+C trocou o clipboard por algo que não
        // serve (não é texto, passou de MAX_SELECTION_BYTES, origem sem resposta). Neste caso o
        // clipboard do usuário precisa voltar.
        match &snapshot {
            Some(snapshot) => restore_if_changed(port, snapshot),
            None if port.clipboard_changes() != changes => port.clipboard_lost(),
            None => {}
        }
        return Err(SelectionError::NoSelection);
    };
    match &snapshot {
        Some(snapshot) => {
            restore(port, snapshot, &copied, true).map_err(SelectionError::RestoreFailed)?;
        }
        None => port.clipboard_lost(),
    }
    Ok(copied)
}

/// Guarda o clipboard. Uma senha interrompe a ferramenta; qualquer outra falha devolve `None`:
/// ela segue, e quem sobrescrever o clipboard chama [`SelectionPort::clipboard_lost`].
fn save_clipboard<P: SelectionPort + ?Sized>(
    port: &P,
) -> Result<Option<ClipSnapshot>, SelectionError> {
    match port.snapshot_clipboard() {
        Ok(snapshot) => Ok(Some(snapshot)),
        Err(SnapshotError::Secret) => Err(SelectionError::ClipboardNotSaved(SnapshotError::Secret)),
        Err(e) => {
            tracing::warn!(error = %e, "clipboard anterior não guardado; seguindo");
            Ok(None)
        }
    }
}

/// Depois de um Ctrl+C que não rendeu texto: se o texto do clipboard já não é o de antes (ou
/// ficou ilegível), devolve `snapshot`. Limitação: com um clipboard anterior sem texto (só
/// imagem, por exemplo) trocado por outro sem texto, a troca não é percebida.
fn restore_if_changed<P: SelectionPort + ?Sized>(port: &P, snapshot: &ClipSnapshot) {
    if snapshot.is_empty() {
        return;
    }
    if let Ok(now) = port.clipboard_text()
        && now.as_deref() == snapshot.text()
    {
        return;
    }
    if let Some(text) = snapshot.text() {
        port.expect_transient(&[text]);
    }
    match port.offer_clipboard(snapshot.content()) {
        Ok(()) => tracing::info!("cópia sem texto utilizável; clipboard anterior devolvido"),
        Err(e) => tracing::warn!(kind = ?e.kind(), "clipboard anterior não restaurado"),
    }
}

/// Devolve `snapshot` ao clipboard, se o clipboard ainda tem `ours` (senão o usuário já copiou
/// outra coisa, que fica). Clipboard vazio antes: nada a devolver. `mark`: avisar o histórico
/// de que a restauração é transitória (quem já avisou passa `false`).
fn restore<P: SelectionPort + ?Sized>(
    port: &P,
    snapshot: &ClipSnapshot,
    ours: &str,
    mark: bool,
) -> io::Result<()> {
    if snapshot.is_empty() {
        return Ok(());
    }
    match port.clipboard_text()? {
        Some(text) if text == ours => {}
        _ => {
            tracing::info!("clipboard mudou durante a seleção; não restaurado");
            return Ok(());
        }
    }
    if mark && let Some(text) = snapshot.text() {
        port.expect_transient(&[text]);
    }
    port.offer_clipboard(snapshot.content())
}

/// Cola `text` no lugar da seleção atual (clipboard + Ctrl+V) e devolve o clipboard anterior
/// depois de [`RESTORE_DELAY`]. Num terminal (`terminal`), o texto vai numa linha só e sem
/// sequências de escape (um Enter colado executaria um comando). Com uma senha no clipboard,
/// nada é feito.
pub fn replace_selection<P: SelectionPort + ?Sized>(
    port: &P,
    text: &str,
    terminal: bool,
) -> Result<(), SelectionError> {
    replace_in(port, text, terminal, None, None)
}

/// Como [`replace_selection`], conferindo `expected_app` depois de salvar o clipboard e logo
/// antes de enviar o atalho de colar (inclusive depois de preparar a oferta e esperar o foco).
pub fn replace_selection_in<P: SelectionPort + ?Sized>(
    port: &P,
    text: &str,
    terminal: bool,
    expected_app: &str,
) -> Result<(), SelectionError> {
    let app = Some(expected_app.to_owned());
    replace_in(port, text, terminal, Some(&app), None)
}

/// Substitui a reescrita pelo ditado original. Ctrl+Z em terminal é suspensão de processo.
pub fn replace_dictation_original<P: SelectionPort + ?Sized>(
    port: &P,
    text: &str,
    terminal: bool,
    expected_app: &str,
    clipboard: &ClipboardStamp,
) -> Result<(), SelectionError> {
    let app = Some(expected_app.to_owned());
    replace_in(port, text, terminal, Some(&app), Some(clipboard))
}

/// [`replace_selection`], conferindo (se `expected_app` vier) que a janela ativa ainda é a da
/// leitura logo antes de tocar no clipboard: salvar o clipboard pode levar segundos.
fn replace_in<P: SelectionPort + ?Sized>(
    port: &P,
    original: &str,
    terminal: bool,
    expected_app: Option<&Option<String>>,
    clipboard: Option<&ClipboardStamp>,
) -> Result<(), SelectionError> {
    let dictation_original = clipboard.is_some();
    let app = if terminal {
        AppKind::Terminal
    } else {
        AppKind::Other
    };
    let mut text = sanitize_output(original, app);
    if text.trim().is_empty() {
        return Err(SelectionError::EmptyResult);
    }
    if !terminal {
        // `sanitize_output` corta as quebras finais (bom para o ditado); aqui elas fazem parte
        // da seleção (linha inteira selecionada) e, sem elas, a linha seguinte gruda.
        let newlines = original
            .chars()
            .rev()
            .take_while(|&c| c == '\n' || c == '\r')
            .filter(|&c| c == '\n')
            .count();
        text.extend(std::iter::repeat_n('\n', newlines));
    }
    let saved = match clipboard {
        Some(stamp) => {
            let snapshot = port
                .snapshot_clipboard()
                .map_err(SelectionError::ClipboardNotSaved)?;
            if !stamp.matches(&snapshot, port.clipboard_changes()) {
                return Err(SelectionError::ClipboardChanged);
            }
            Some(snapshot)
        }
        None => save_clipboard(port)?,
    };
    if let Some(app) = expected_app
        && port.active_app() != *app
    {
        return Err(SelectionError::FocusChanged);
    }
    if saved.is_none() {
        port.clipboard_lost();
    }
    // Vazio = nada a devolver.
    let snapshot = saved.unwrap_or_default();
    let mut transient = vec![text.as_str()];
    transient.extend(snapshot.text());
    port.expect_transient(&transient);
    let pasted = port
        .offer_clipboard(SelectionContent::text(&text))
        .map_err(SelectionError::Io)
        .and_then(|()| {
            if !port.wait_focus() || expected_app.is_some_and(|app| port.active_app() != *app) {
                return Err(SelectionError::FocusChanged);
            }
            if dictation_original && !terminal {
                port.send_combo("ctrl+z").map_err(SelectionError::Io)?;
                if expected_app.is_some_and(|app| port.active_app() != *app) {
                    return Err(SelectionError::FocusChanged);
                }
            }
            port.send_combo(paste_combo(terminal))
                .map_err(SelectionError::Io)
        });
    let restore_before = || {
        if dictation_original && snapshot.is_empty() {
            if port.clipboard_text()?.as_deref() == Some(text.as_str()) {
                port.offer_clipboard(snapshot.content())?;
            }
            Ok(())
        } else {
            restore(port, &snapshot, &text, false)
        }
    };
    if let Err(e) = pasted {
        if let Err(restore_error) = restore_before() {
            tracing::warn!(kind = ?restore_error.kind(), "clipboard anterior não restaurado");
        }
        return Err(e);
    }
    port.wait(RESTORE_DELAY);
    restore_before().map_err(SelectionError::RestoreFailed)
}

/// **API das ferramentas de texto** (IA da Task 1, transformações sem IA da Task 2).
///
/// Lê a seleção ([`read_selection`]), chama `f` com o texto selecionado e cola o resultado no
/// lugar ([`replace_selection`]), devolvendo o clipboard do usuário. Garantias:
///
/// - Sem seleção: `Err(TransformError::Selection(SelectionError::NoSelection))`, sem chamar `f`.
/// - `f` falhou (`Err(e)`): `Err(TransformError::Transform(e))` e NADA é colado.
/// - `f` devolveu o mesmo texto: `Ok(Transformed::Unchanged)`, nada é colado.
/// - A janela ativa mudou enquanto `f` rodava (uma IA demora) ou enquanto o clipboard era
///   salvo: `SelectionError::FocusChanged`, nada é colado.
/// - Fora de terminal, o recuo inicial e a quebra de linha final da seleção que `f` cortar
///   voltam ao resultado.
/// - Resultado vazio: `SelectionError::EmptyResult` (não apaga a seleção).
/// - O clipboard volta ao que era depois da colagem; se não pôde ser guardado, o port é avisado
///   ([`SelectionPort::clipboard_lost`]). Com uma senha nele, nada é tocado.
///
/// Bloqueia (leituras com prazo, esperas de algumas centenas de ms e o tempo de `f`): chame de
/// uma thread de trabalho, nunca do laço de input. `terminal` = o app ativo é um terminal
/// (`toolboxd` decide por `dictation.terminal_apps`). Os avisos ao usuário saem de
/// [`SelectionError::user_message`]; `f` não deve registrar o texto em log.
///
/// ```ignore
/// let port = WaylandPort::new(&monitor, &keys, &|texts| transient.expect_any(texts), &|| app());
/// match transform_selection(&port, terminal, |text| Ok::<_, String>(text.to_uppercase())) {
///     Ok(Transformed::Replaced) => aviso("Maiúsculas: texto substituído"),
///     Ok(Transformed::Unchanged) => aviso("Nada a mudar"),
///     Err(TransformError::Selection(e)) => aviso(e.user_message()),
///     Err(TransformError::Transform(e)) => aviso(&e),
/// }
/// ```
pub fn transform_selection<P, E, F>(
    port: &P,
    terminal: bool,
    f: F,
) -> Result<Transformed, TransformError<E>>
where
    P: SelectionPort + ?Sized,
    F: FnOnce(&str) -> Result<String, E>,
{
    // Antes da leitura: uma troca depois deste ponto pode ser uma seleção nova do usuário.
    let primary_before = port.primary_changes();
    let selected = read_selection(port, terminal).map_err(TransformError::Selection)?;
    let mut out = f(&selected.text).map_err(TransformError::Transform)?;
    if !terminal {
        out = keep_edges(&selected.text, out);
    }
    if out == selected.text {
        return Ok(Transformed::Unchanged);
    }
    // O leave do cartão pode chegar antes de o KWin publicar o app que recebeu o teclado.
    if !port.wait_focus() || port.active_app() != selected.app {
        return Err(TransformError::Selection(SelectionError::FocusChanged));
    }
    let replaced = replace_in(port, &out, terminal, Some(&selected.app), None);
    if matches!(replaced, Ok(()) | Err(SelectionError::RestoreFailed(_))) {
        // O resultado foi colado: a seleção lida já não existe.
        consume_primary(port, primary_before, &selected.text);
    }
    replaced.map_err(TransformError::Selection)?;
    Ok(Transformed::Replaced)
}

/// Esvazia a PRIMARY depois de colar o resultado no lugar dela. Só depois da colagem: alguns
/// apps desfazem a seleção visível ao perder a PRIMARY, e o Ctrl+V precisa dela marcada. Uma
/// falha aqui não desfaz a substituição: fica no log, e a próxima ação pode ler a PRIMARY velha.
///
/// Só esvazia se a PRIMARY ainda é a seleção lida: o contador de trocas (`before`, tirado antes
/// da leitura) não andou, ou andou mas o texto dela continua igual a `selected` (o app
/// reofereceu a mesma seleção, ou o monitor só viu a seleção lida depois de `before`). Se o
/// usuário selecionou outra coisa durante a colagem, a seleção nova fica. Resta uma janela de
/// milissegundos entre a conferência e o pedido ao compositor.
fn consume_primary<P: SelectionPort + ?Sized>(port: &P, before: Option<u64>, selected: &str) {
    let unchanged = before.is_some() && port.primary_changes() == before;
    if !unchanged {
        match port.primary_text() {
            Ok(Some(now)) if now == selected => {}
            Ok(_) => {
                tracing::debug!("PRIMARY trocou durante a substituição; seleção nova mantida");
                return;
            }
            Err(e) => {
                tracing::warn!(kind = ?e.kind(), "PRIMARY ilegível; não esvaziada");
                return;
            }
        }
    }
    match port.clear_primary() {
        Ok(()) => tracing::debug!("PRIMARY esvaziada após a substituição"),
        Err(e) => tracing::warn!(kind = ?e.kind(), "PRIMARY não esvaziada após a substituição"),
    }
}

/// Devolve ao resultado o espaço das bordas da seleção (recuo da primeira linha, quebra de
/// linha final) que a transformação cortou: a IA devolve o texto aparado, e colar sem eles
/// juntaria linhas ou tiraria o recuo.
fn keep_edges(selected: &str, out: String) -> String {
    if out.trim().is_empty() {
        return out;
    }
    let lead = &selected[..selected.len() - selected.trim_start().len()];
    let trail = &selected[selected.trim_end().len()..];
    let mut s = String::with_capacity(lead.len() + out.len() + trail.len());
    if !out.starts_with(char::is_whitespace) {
        s.push_str(lead);
    }
    s.push_str(&out);
    if !out.ends_with(char::is_whitespace) {
        s.push_str(trail);
    }
    s
}

// ================================================================================ real

/// Avisa o histórico de clipboard dos textos transitórios.
pub type TransientFn<'a> = &'a (dyn Fn(&[&str]) + Sync);
/// `app_id` da janela ativa.
pub type ActiveAppFn<'a> = &'a (dyn Fn() -> Option<String> + Sync);

/// [`SelectionPort`] real: leituras avulsas por `ext_data_control_v1`, oferta pelo monitor de
/// clipboard do daemon (que mantém a oferta viva) e atalhos pelo teclado virtual.
pub struct WaylandPort<'a> {
    monitor: &'a ClipboardMonitor,
    keys: &'a dyn KeySink,
    transient: TransientFn<'a>,
    active_app: ActiveAppFn<'a>,
    app_focus: Option<&'a crate::focus::FocusGate>,
    lost: AtomicBool,
}

impl std::fmt::Debug for WaylandPort<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandPort").finish_non_exhaustive()
    }
}

impl<'a> WaylandPort<'a> {
    pub fn new(
        monitor: &'a ClipboardMonitor,
        keys: &'a dyn KeySink,
        transient: TransientFn<'a>,
        active_app: ActiveAppFn<'a>,
    ) -> Self {
        Self {
            monitor,
            keys,
            transient,
            active_app,
            app_focus: None,
            lost: AtomicBool::new(false),
        }
    }

    /// Espera também o relatório do KWin depois de uma janela do próprio daemon perder o foco.
    pub fn with_app_focus(mut self, gate: &'a crate::focus::FocusGate) -> Self {
        self.app_focus = Some(gate);
        self
    }

    /// O clipboard anterior se perdeu desde a última consulta?
    pub fn take_clipboard_lost(&self) -> bool {
        self.lost.swap(false, Ordering::AcqRel)
    }
}

impl SelectionPort for WaylandPort<'_> {
    fn primary_text(&self) -> io::Result<Option<String>> {
        read_text(Which::Primary)
    }
    fn clipboard_text(&self) -> io::Result<Option<String>> {
        read_text(Which::Clipboard)
    }
    fn snapshot_clipboard(&self) -> Result<ClipSnapshot, SnapshotError> {
        snapshot_from(self.monitor.own_content(), || {
            OneShot::open(Which::Clipboard)
        })
    }
    fn clipboard_lost(&self) {
        self.lost.store(true, Ordering::Release);
    }
    fn offer_clipboard(&self, content: SelectionContent) -> io::Result<()> {
        self.monitor.set_selection(content, OFFER_WAIT)
    }
    fn clear_primary(&self) -> io::Result<()> {
        self.monitor.clear_primary(OFFER_WAIT)
    }
    fn clipboard_changes(&self) -> Option<u64> {
        Some(self.monitor.selection_changes())
    }
    fn primary_changes(&self) -> Option<u64> {
        Some(self.monitor.primary_changes())
    }
    fn send_combo(&self, combo: &str) -> io::Result<()> {
        self.keys.send_combo(combo)
    }
    fn wait_focus(&self) -> bool {
        use crate::focus::{FOCUS_TIMEOUT, MENU_KEYBOARD};

        MENU_KEYBOARD.wait_released(FOCUS_TIMEOUT)
            && self
                .app_focus
                .is_none_or(|gate| gate.wait_released(FOCUS_TIMEOUT))
    }
    fn wait(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
    fn expect_transient(&self, texts: &[&str]) {
        (self.transient)(texts);
    }
    fn active_app(&self) -> Option<String> {
        (self.active_app)()
    }
}

/// Texto da PRIMARY agora (`None`: vazia, sem texto, segredo ou acima do limite).
pub fn read_primary_text() -> io::Result<Option<String>> {
    read_text(Which::Primary)
}

/// Texto do CLIPBOARD agora (`None`: vazio, sem texto, segredo ou acima do limite).
pub fn read_clipboard_text() -> io::Result<Option<String>> {
    read_text(Which::Clipboard)
}

/// Cópia inteira do CLIPBOARD agora, para restaurar depois ([`restorable_mimes`]).
pub fn snapshot_clipboard() -> Result<ClipSnapshot, SnapshotError> {
    snapshot_from(None, || OneShot::open(Which::Clipboard))
}

/// A oferta atual do clipboard, para o snapshot (o real é a [`OneShot`]; os testes usam falsas).
trait OfferReader {
    fn mimes(&self) -> &[String];
    /// Lê `mime` até o fim. `Ok(None)`: passou de `limit`.
    fn read(&mut self, mime: &str, limit: usize, deadline: Instant) -> io::Result<Option<Vec<u8>>>;
}

/// `own`: o conteúdo que o próprio ToolBox está oferecendo agora; vem da memória, sem pedir
/// nada ao compositor. Senão lê de `open` o formato principal (o texto; sem texto, a imagem ou o
/// primeiro formato) e, com um prazo curto cada, os demais de [`restorable_mimes`].
fn snapshot_from<R: OfferReader>(
    own: Option<SelectionContent>,
    open: impl FnOnce() -> io::Result<Option<R>>,
) -> Result<ClipSnapshot, SnapshotError> {
    if let Some(content) = own {
        return Ok(ClipSnapshot::from_parts(content.into_parts()));
    }
    let deadline = Instant::now() + SNAPSHOT_DEADLINE;
    let Some(mut shot) = open().map_err(SnapshotError::Unavailable)? else {
        return Ok(ClipSnapshot::default());
    };
    // Dica sem resposta: na dúvida, segredo (e o conteúdo não é lido).
    if is_secret(&mut shot, deadline).unwrap_or(true) {
        return Err(SnapshotError::Secret);
    }
    let mut mimes = restorable_mimes(shot.mimes());
    let main = text_mime(&mimes)
        .and_then(|want| mimes.iter().position(|m| m == want))
        .or_else(|| mimes.iter().position(|m| is_image(m)))
        .unwrap_or(0);
    if main < mimes.len() {
        let main = mimes.remove(main);
        mimes.insert(0, main);
    }
    let mut parts: Vec<(String, Arc<[u8]>)> = Vec::with_capacity(mimes.len());
    let mut total = 0usize;
    for mime in mimes {
        let essential = parts.is_empty();
        let until = if essential {
            deadline
        } else {
            deadline.min(Instant::now() + SNAPSHOT_EXTRA_WAIT)
        };
        let error = match shot.read(&mime, MAX_PART_BYTES, until) {
            Ok(Some(data)) if total + data.len() <= MAX_SNAPSHOT_BYTES => {
                total += data.len();
                parts.push((mime, Arc::from(data)));
                continue;
            }
            Ok(_) => SnapshotError::TooLarge,
            Err(e) => SnapshotError::Unavailable(e),
        };
        if essential {
            return Err(error);
        }
        tracing::debug!(%error, "formato do clipboard fora da cópia");
    }
    tracing::debug!(
        parts = parts.len(),
        bytes = total,
        "clipboard salvo para restaurar"
    );
    Ok(ClipSnapshot::from_parts(parts))
}

/// A origem marcou o conteúdo como segredo?
fn is_secret<R: OfferReader>(offer: &mut R, deadline: Instant) -> io::Result<bool> {
    if !offer.mimes().iter().any(|m| m == HINT_MIME) {
        return Ok(false);
    }
    // Dica ilegível: na dúvida, segredo.
    Ok(offer
        .read(HINT_MIME, MAX_HINT_BYTES, deadline)?
        .is_none_or(|hint| hint.trim_ascii() == b"secret"))
}

fn is_image(mime: &str) -> bool {
    mime.starts_with("image/") || mime.starts_with("application/x-qt-image")
}

/// MIME do clipboard que vale guardar para restaurar: o texto (e os aliases), [`KEPT_MIMES`] e
/// uma imagem só (PNG de preferência, depois JPEG, depois a primeira). Os formatos internos dos
/// apps ficam de fora: são muitos e há origem que nunca responde a alguns. Sem nenhum dos
/// conhecidos, o primeiro MIME de conteúdo.
pub fn restorable_mimes(mimes: &[String]) -> Vec<String> {
    let image = ["image/png", "image/jpeg"]
        .iter()
        .find(|want| mimes.iter().any(|m| m == *want))
        .map(|m| (*m).to_owned())
        .or_else(|| mimes.iter().find(|m| is_image(m)).cloned());
    let mut out: Vec<String> = Vec::new();
    for m in mimes {
        let keep = if is_image(m) {
            image.as_deref() == Some(m.as_str())
        } else {
            let m = m.as_str();
            crate::clipboard::TEXT_OFFER_MIMES.contains(&m) || KEPT_MIMES.contains(&m)
        };
        if keep && !out.contains(m) {
            out.push(m.clone());
        }
    }
    if out.is_empty() {
        // Nomes sem `/` são metadados do X11 (TARGETS, SAVE_TARGETS...), não conteúdo.
        out.extend(
            mimes
                .iter()
                .find(|m| m.contains('/') && *m != HINT_MIME && !crate::clipboard::is_own_mime(m))
                .cloned(),
        );
    }
    out
}

/// O MIME de texto preferido entre os oferecidos.
fn text_mime(mimes: &[String]) -> Option<&'static str> {
    TEXT_MIMES
        .iter()
        .copied()
        .find(|want| mimes.iter().any(|m| m == want))
}

fn read_text(which: Which) -> io::Result<Option<String>> {
    let deadline = Instant::now() + READ_DEADLINE;
    let Some(mut shot) = OneShot::open(which)? else {
        return Ok(None);
    };
    let Some(mime) = text_mime(&shot.mimes) else {
        return Ok(None);
    };
    if is_secret(&mut shot, deadline)? {
        return Ok(None);
    }
    Ok(shot
        .read(mime, MAX_SELECTION_BYTES, deadline)?
        .and_then(|data| String::from_utf8(data).ok()))
}

fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Clipboard,
    Primary,
}

/// Conexão avulsa ao compositor com a oferta atual de uma seleção. Fecha tudo no `Drop`.
struct OneShot {
    connection: Connection,
    _queue: EventQueue<Reader>,
    device: ExtDataControlDeviceV1,
    offer: ExtDataControlOfferV1,
    mimes: Vec<String>,
}

impl OneShot {
    /// `None`: a seleção pedida está vazia.
    fn open(which: Which) -> io::Result<Option<Self>> {
        let connection = Connection::connect_to_env().map_err(io_error)?;
        let (globals, mut queue) = registry_queue_init::<Reader>(&connection).map_err(io_error)?;
        let qh = queue.handle();
        let manager: ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "o compositor não expõe ext_data_control_manager_v1",
            )
        })?;
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).map_err(io_error)?;
        let device = manager.get_data_device(&seat, &qh, ());
        let mut reader = Reader::default();
        // O device novo recebe a seleção e a PRIMARY atuais (com os MIME) logo de cara.
        queue.roundtrip(&mut reader).map_err(io_error)?;
        manager.destroy();
        let (wanted, other) = match which {
            Which::Clipboard => (reader.clipboard.take(), reader.primary.take()),
            Which::Primary => (reader.primary.take(), reader.clipboard.take()),
        };
        if let Some(o) = other {
            o.destroy();
        }
        let Some(offer) = wanted else {
            device.destroy();
            let _ = connection.flush();
            return Ok(None);
        };
        let mimes = offer
            .data::<Mimes>()
            .and_then(|m| m.lock().ok().map(|m| m.clone()))
            .unwrap_or_default();
        Ok(Some(Self {
            connection,
            _queue: queue,
            device,
            offer,
            mimes,
        }))
    }
}

impl OfferReader for OneShot {
    fn mimes(&self) -> &[String] {
        &self.mimes
    }

    /// Lê `mime` até o fim. `Ok(None)`: passou de `limit`.
    fn read(&mut self, mime: &str, limit: usize, deadline: Instant) -> io::Result<Option<Vec<u8>>> {
        let (rx, tx) = crate::clipboard::open_pipe()?;
        self.offer.receive(mime.to_owned(), tx.as_fd());
        self.connection.flush().map_err(io_error)?;
        // A nossa ponta de escrita fecha já: o fim do arquivo chega quando a origem fecha a dela.
        drop(tx);
        let fd = rx.as_raw_fd();
        let mut file = File::from(rx);
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            match file.read(&mut chunk) {
                Ok(0) => return Ok(Some(buf)),
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > limit {
                        return Ok(None);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "a origem da seleção não respondeu no prazo",
                        ));
                    }
                    let mut fds = [libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    }];
                    match sys::poll(&mut fds, Some(left)) {
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for OneShot {
    fn drop(&mut self) {
        self.offer.destroy();
        self.device.destroy();
        let _ = self.connection.flush();
    }
}

/// Estado da conexão avulsa: as ofertas atuais de cada seleção.
#[derive(Default)]
struct Reader {
    clipboard: Option<ExtDataControlOfferV1>,
    primary: Option<ExtDataControlOfferV1>,
}

/// MIME acumulados de uma oferta.
type Mimes = Mutex<Vec<String>>;

impl Dispatch<WlRegistry, GlobalListContents> for Reader {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for Reader {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wayland_client::protocol::wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for Reader {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for Reader {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::Selection { id } => {
                if let Some(old) = std::mem::replace(&mut state.clipboard, id) {
                    old.destroy();
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id } => {
                if let Some(old) = std::mem::replace(&mut state.primary, id) {
                    old.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(Reader, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, Mimes::default()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, Mimes> for Reader {
    fn event(
        _: &mut Self,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event
            && let Ok(mut m) = mimes.lock()
        {
            m.push(mime_type);
        }
    }
}

// ================================================================================ testes

#[cfg(test)]
mod tests {
    use super::*;

    /// Porta sobre o mesmo registro do monitor real (`Owned`), sem compositor.
    struct OwnedPort(RefCell<crate::clipboard::Owned>);

    impl SelectionPort for OwnedPort {
        fn primary_text(&self) -> io::Result<Option<String>> {
            Ok(None)
        }
        fn clipboard_text(&self) -> io::Result<Option<String>> {
            Ok(self
                .0
                .borrow()
                .offered()
                .filter(|c| c.get("x-kde-passwordManagerHint").is_none())
                .and_then(|c| c.get("text/plain").map(<[u8]>::to_vec))
                .and_then(|b| String::from_utf8(b).ok()))
        }
        fn snapshot_clipboard(&self) -> Result<ClipSnapshot, SnapshotError> {
            snapshot_from(self.0.borrow().content(), || Ok(None::<FakeOffer>))
        }
        fn offer_clipboard(&self, content: SelectionContent) -> io::Result<()> {
            self.0.borrow_mut().set(content);
            Ok(())
        }
        fn clear_primary(&self) -> io::Result<()> {
            Ok(())
        }
        fn send_combo(&self, _: &str) -> io::Result<()> {
            Ok(())
        }
        fn wait(&self, _: Duration) {}
        fn expect_transient(&self, _: &[&str]) {}
        fn active_app(&self) -> Option<String> {
            None
        }
    }

    #[test]
    fn ferramenta_de_texto_durante_a_sequencia_devolve_o_clipboard_de_antes() {
        let mut owned = crate::clipboard::Owned::default();
        let mut item = SelectionContent::text("item da sequência").into_parts();
        item.push((
            "x-kde-passwordManagerHint".into(),
            Arc::from(&b"secret"[..]),
        ));
        owned.set_sequence(
            SelectionContent::from_parts(item),
            Some(SelectionContent::text("de antes")),
        );
        let port = OwnedPort(RefCell::new(owned));
        replace_selection(&port, "resultado", false).unwrap();
        assert_eq!(port.clipboard_text().unwrap().as_deref(), Some("de antes"));
    }
    use std::cell::{Cell, RefCell};

    /// Sistema falso: PRIMARY, clipboard, app ativo e o que cada atalho faz.
    #[derive(Default)]
    struct Fake {
        primary: Option<String>,
        /// A PRIMARY foi esvaziada pelo ToolBox (até o usuário selecionar de novo).
        primary_cleared: Cell<bool>,
        clipboard: RefCell<ClipSnapshot>,
        /// O que um Ctrl+C copia (None = nada selecionado: o clipboard não muda).
        copy: Option<String>,
        /// App comum: o Ctrl+C copia o que está selecionado (o mesmo da PRIMARY).
        copies_primary: bool,
        /// O clipboard ficou com isto durante a espera da restauração (o usuário copiou).
        copied_meanwhile: Option<String>,
        /// O Ctrl+C copia algo sem texto (uma imagem, um arquivo, ou texto acima do limite).
        copy_non_text: bool,
        snapshot_error: Option<fn() -> SnapshotError>,
        /// Quantos snapshots ainda funcionam antes de passarem a estourar o prazo.
        snapshots_left: Cell<Option<u32>>,
        fail_paste: bool,
        /// `app_id` devolvido a cada consulta, em ordem (o último se repete).
        apps: RefCell<Vec<Option<String>>>,
        /// O primeiro relatório depois que o cartão devolve o teclado.
        app_after_preview: RefCell<Option<String>>,
        /// O que foi colado (o clipboard no momento do Ctrl+V).
        pasted: RefCell<Vec<String>>,
        transient: RefCell<Vec<String>>,
        log: RefCell<Vec<String>>,
        /// Contador de trocas do clipboard (`None`: o port não sabe, como antes).
        changes: Cell<Option<u64>>,
        /// O usuário selecionou isto durante a espera da restauração (PRIMARY nova).
        selected_meanwhile: Option<String>,
        /// PRIMARY trocada depois do início (por `selected_meanwhile`); vale sobre `primary`.
        new_primary: RefCell<Option<String>>,
        /// Contador de trocas da PRIMARY (`None`: o port não sabe).
        primary_changes: Cell<Option<u64>>,
    }

    impl Fake {
        /// Clipboard com `text` e um app ativo conhecido, que não é terminal.
        fn with_clipboard(text: &str) -> Self {
            Self {
                clipboard: RefCell::new(ClipSnapshot::text_only(text)),
                apps: RefCell::new(vec![Some("org.kde.kate".into())]),
                ..Self::default()
            }
        }
        fn clip_text(&self) -> Option<String> {
            self.clipboard.borrow().text().map(str::to_owned)
        }
        fn log(&self, s: impl Into<String>) {
            self.log.borrow_mut().push(s.into());
        }
        /// O usuário seleciona de novo (mesmo que seja o mesmo texto): o app oferece a PRIMARY.
        fn select_again(&self) {
            self.primary_cleared.set(false);
        }
        /// O clipboard trocou de oferta (cópia de um app ou do ToolBox).
        fn bump(&self) {
            self.changes.set(self.changes.get().map(|n| n + 1));
        }
        fn bump_primary(&self) {
            self.primary_changes
                .set(self.primary_changes.get().map(|n| n + 1));
        }
    }

    #[test]
    fn original_desfaz_no_editor_e_no_terminal_so_cola() {
        for (terminal, expected) in [
            (false, &["ctrl+z", "ctrl+v"][..]),
            (true, &["ctrl+shift+v"][..]),
        ] {
            let port = Fake::with_clipboard("antes");
            let stamp =
                ClipboardStamp::from_snapshot(&port.clipboard.borrow(), port.clipboard_changes());
            replace_dictation_original(
                &port,
                "original sintético",
                terminal,
                "org.kde.kate",
                &stamp,
            )
            .unwrap();
            let log = port.log.borrow();
            let keys: Vec<_> = log
                .iter()
                .map(String::as_str)
                .filter(|s| s.starts_with("ctrl+"))
                .collect();
            assert_eq!(keys, expected);
            assert!(log.iter().any(|event| event == "offer:original sintético"));
            assert_eq!(port.clip_text().as_deref(), Some("antes"));
        }
    }

    #[test]
    fn revisao_clipboard_mudou_bloqueia_desfazer_e_colar_original() {
        for recopied_same_text in [false, true] {
            let port = Fake::with_clipboard("antes");
            port.changes.set(Some(7));
            let stamp = ClipboardStamp::from_snapshot(
                &port.snapshot_clipboard().unwrap(),
                port.clipboard_changes(),
            );
            if recopied_same_text {
                port.bump(); // Outra oferta pode ter os mesmos bytes.
            } else {
                *port.clipboard.borrow_mut() = ClipSnapshot::text_only("depois");
            }
            assert!(matches!(
                replace_dictation_original(
                    &port,
                    "original sintético",
                    false,
                    "org.kde.kate",
                    &stamp
                ),
                Err(SelectionError::ClipboardChanged)
            ));
            assert_eq!(*port.log.borrow(), ["snapshot"; 2]);
        }
    }

    #[test]
    fn original_nao_fica_no_clipboard_se_estava_vazio() {
        let port = Fake {
            apps: RefCell::new(vec![Some("org.kde.kate".into())]),
            ..Fake::default()
        };
        let stamp =
            ClipboardStamp::from_snapshot(&port.clipboard.borrow(), port.clipboard_changes());
        replace_dictation_original(&port, "original sintético", false, "org.kde.kate", &stamp)
            .unwrap();
        assert_eq!(port.clip_text(), None);
    }

    #[test]
    fn original_em_outro_app_nao_envia_atalho() {
        let port = Fake::with_clipboard("antes");
        let stamp =
            ClipboardStamp::from_snapshot(&port.clipboard.borrow(), port.clipboard_changes());
        assert!(matches!(
            replace_dictation_original(
                &port,
                "original sintético",
                false,
                "org.kde.konsole",
                &stamp
            ),
            Err(SelectionError::FocusChanged)
        ));
        assert!(
            !port
                .log
                .borrow()
                .iter()
                .any(|event| event.starts_with("ctrl+"))
        );
        assert_eq!(port.clip_text().as_deref(), Some("antes"));
    }

    impl SelectionPort for Fake {
        fn primary_text(&self) -> io::Result<Option<String>> {
            self.log("primary");
            if self.primary_cleared.get() {
                return Ok(None);
            }
            if let Some(t) = self.new_primary.borrow().as_ref() {
                return Ok(Some(t.clone()));
            }
            Ok(self.primary.clone())
        }
        fn clipboard_text(&self) -> io::Result<Option<String>> {
            Ok(self.clip_text())
        }
        fn snapshot_clipboard(&self) -> Result<ClipSnapshot, SnapshotError> {
            self.log("snapshot");
            match self.snapshots_left.get() {
                Some(0) => {
                    return Err(SnapshotError::Unavailable(io::ErrorKind::TimedOut.into()));
                }
                left => self.snapshots_left.set(left.map(|n| n - 1)),
            }
            match self.snapshot_error {
                Some(e) => Err(e()),
                None => Ok(self.clipboard.borrow().clone()),
            }
        }
        fn offer_clipboard(&self, content: SelectionContent) -> io::Result<()> {
            let parts = content
                .mimes()
                .iter()
                .map(|m| (m.clone(), Arc::from(content.get(m).unwrap_or_default())))
                .collect();
            *self.clipboard.borrow_mut() = ClipSnapshot::from_parts(parts);
            self.bump();
            self.log(format!("offer:{}", self.clip_text().unwrap_or_default()));
            Ok(())
        }
        fn clipboard_changes(&self) -> Option<u64> {
            self.changes.get()
        }
        fn clear_primary(&self) -> io::Result<()> {
            self.log("clear_primary");
            self.primary_cleared.set(true);
            self.bump_primary();
            Ok(())
        }
        fn primary_changes(&self) -> Option<u64> {
            self.primary_changes.get()
        }
        fn send_combo(&self, combo: &str) -> io::Result<()> {
            self.log(combo);
            match combo {
                "ctrl+c" | "ctrl+shift+c" if self.copy_non_text => {
                    *self.clipboard.borrow_mut() = ClipSnapshot::from_parts(vec![(
                        "image/png".into(),
                        Arc::from(&[0x89u8, b'P'][..]),
                    )]);
                }
                "ctrl+c" | "ctrl+shift+c" => {
                    let selected = match &self.copy {
                        Some(t) => Some(t.clone()),
                        None if self.copies_primary && !self.primary_cleared.get() => self
                            .new_primary
                            .borrow()
                            .clone()
                            .or_else(|| self.primary.clone()),
                        None => None,
                    };
                    if let Some(t) = &selected {
                        *self.clipboard.borrow_mut() = ClipSnapshot::text_only(t);
                        self.bump();
                    }
                }
                "ctrl+v" | "ctrl+shift+v" => {
                    if self.fail_paste {
                        return Err(io::Error::new(io::ErrorKind::NotConnected, "sem teclado"));
                    }
                    let t = self.clip_text().unwrap_or_default();
                    self.pasted.borrow_mut().push(t);
                }
                _ => {}
            }
            Ok(())
        }
        fn wait_focus(&self) -> bool {
            if let Some(app) = self.app_after_preview.borrow_mut().take() {
                *self.apps.borrow_mut() = vec![Some(app)];
            }
            true
        }
        fn wait(&self, duration: Duration) {
            self.log(format!("wait:{}", duration.as_millis()));
            if duration == RESTORE_DELAY
                && let Some(t) = &self.copied_meanwhile
            {
                *self.clipboard.borrow_mut() = ClipSnapshot::text_only(t);
            }
            if duration == RESTORE_DELAY
                && let Some(t) = &self.selected_meanwhile
            {
                *self.new_primary.borrow_mut() = Some(t.clone());
                self.primary_cleared.set(false);
                self.bump_primary();
            }
        }
        fn expect_transient(&self, texts: &[&str]) {
            self.transient
                .borrow_mut()
                .extend(texts.iter().map(|t| (*t).to_owned()));
        }
        fn clipboard_lost(&self) {
            self.log("lost");
        }
        fn active_app(&self) -> Option<String> {
            let mut apps = self.apps.borrow_mut();
            if apps.len() > 1 {
                apps.remove(0)
            } else {
                apps.first().cloned().flatten()
            }
        }
    }

    fn upper(text: &str) -> Result<String, String> {
        Ok(text.to_uppercase())
    }

    #[test]
    fn a_known_app_never_uses_a_stale_primary() {
        let fake = Fake {
            primary: Some("velho".into()),
            copy: Some("atual".into()),
            ..Fake::with_clipboard("anterior")
        };
        assert_eq!(read_selection(&fake, false).expect("seleção").text, "atual");
        let fake = Fake {
            primary: Some("velho".into()),
            ..Fake::with_clipboard("anterior")
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::NoSelection)
        ));
    }

    #[test]
    fn primary_selection_is_read_without_touching_the_clipboard() {
        let fake = Fake {
            primary: Some("texto selecionado".into()),
            apps: RefCell::new(vec![None]),
            ..Fake::with_clipboard("anterior")
        };
        let sel = read_selection(&fake, false).expect("seleção");
        assert_eq!(sel.text, "texto selecionado");
        assert_eq!(sel.source, Source::Primary);
        assert_eq!(*fake.log.borrow(), ["primary"]);
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
        // O Debug nunca mostra o texto.
        assert!(!format!("{sel:?}").contains("selecionado"));
    }

    #[test]
    fn copy_fallback_reads_and_restores_the_previous_clipboard() {
        let fake = Fake {
            primary: Some("   ".into()),
            copy: Some("copiado".into()),
            ..Fake::with_clipboard("anterior")
        };
        let sel = read_selection(&fake, false).expect("seleção");
        assert_eq!(sel.text, "copiado");
        assert_eq!(sel.source, Source::Copy);
        // App conhecido e não terminal: a reserva roda.
        assert_eq!(sel.app.as_deref(), Some("org.kde.kate"));
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
        assert_eq!(
            *fake.log.borrow(),
            ["snapshot", "ctrl+c", "wait:50", "offer:anterior"]
        );
        // A restauração não volta como cópia nova no histórico.
        assert_eq!(*fake.transient.borrow(), ["anterior"]);
    }

    #[test]
    fn copy_fallback_accepts_a_copy_equal_to_the_previous_clipboard() {
        // O relato: "Agora (Unix)" colou o número (clipboard antes vazio, então o número ficou
        // nele); o usuário seleciona esse número num app sem PRIMARY e pede Unix → data. O
        // Ctrl+C copia o mesmo texto que já estava no clipboard: só o contador mostra a cópia.
        let fake = Fake {
            copy: Some("1796307200".into()),
            changes: Cell::new(Some(7)),
            ..Fake::with_clipboard("1796307200")
        };
        let sel = read_selection(&fake, false).expect("seleção");
        assert_eq!(sel.text, "1796307200");
        assert_eq!(sel.source, Source::Copy);
        assert_eq!(fake.clip_text().as_deref(), Some("1796307200"));
    }

    #[test]
    fn copy_fallback_with_nothing_selected_stays_no_selection() {
        // Mesmo clipboard e nenhuma troca: nada selecionado (com ou sem contador).
        for changes in [Some(3), None] {
            let fake = Fake {
                changes: Cell::new(changes),
                ..Fake::with_clipboard("1796307200")
            };
            assert!(matches!(
                read_selection(&fake, false),
                Err(SelectionError::NoSelection)
            ));
            assert_eq!(fake.changes.get(), changes, "nada foi oferecido");
        }
        // Sem contador, uma cópia igual ao clipboard continua indistinguível (como antes).
        let fake = Fake {
            copy: Some("igual".into()),
            ..Fake::with_clipboard("igual")
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::NoSelection)
        ));
    }

    #[test]
    fn copy_fallback_never_runs_in_a_terminal() {
        let fake = Fake {
            copy: Some("ls -la".into()),
            apps: RefCell::new(vec![Some("org.kde.konsole".into())]),
            ..Fake::with_clipboard("anterior")
        };
        assert!(matches!(
            read_selection(&fake, true),
            Err(SelectionError::NoSelection)
        ));
        // Nenhum atalho (Ctrl+C seria SIGINT) e o clipboard nem foi lido.
        assert_eq!(*fake.log.borrow(), ["primary"]);
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
    }

    #[test]
    fn copy_fallback_never_runs_with_an_unknown_app() {
        let fake = Fake {
            copy: Some("copiado".into()),
            apps: RefCell::new(vec![None]),
            ..Fake::with_clipboard("anterior")
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::NoSelection)
        ));
        assert_eq!(*fake.log.borrow(), ["primary"]);
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
    }

    #[test]
    fn nothing_selected_is_reported_and_the_clipboard_is_untouched() {
        let fake = Fake::with_clipboard("anterior");
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::NoSelection)
        ));
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
        assert!(!fake.log.borrow().iter().any(|c| c.starts_with("offer")));
        assert_eq!(
            SelectionError::NoSelection.user_message(),
            "Selecione um texto primeiro"
        );
    }

    #[test]
    fn copy_fallback_is_skipped_when_the_clipboard_cannot_be_saved() {
        let fake = Fake {
            copy: Some("copiado".into()),
            snapshot_error: Some(|| SnapshotError::Secret),
            ..Fake::with_clipboard("senha")
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::ClipboardNotSaved(SnapshotError::Secret))
        ));
        assert!(!fake.log.borrow().iter().any(|c| c == "ctrl+c"));
        assert_eq!(fake.clip_text().as_deref(), Some("senha"));
    }

    #[test]
    fn replace_pastes_and_restores_the_previous_clipboard() {
        let fake = Fake::with_clipboard("anterior");
        replace_selection(&fake, "novo texto", false).expect("substituído");
        assert_eq!(*fake.pasted.borrow(), ["novo texto"]);
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
        assert_eq!(
            *fake.log.borrow(),
            [
                "snapshot",
                "offer:novo texto",
                "ctrl+v",
                "wait:600",
                "offer:anterior"
            ]
        );
        // O resultado e a restauração ficam fora do histórico.
        assert_eq!(*fake.transient.borrow(), ["novo texto", "anterior"]);
    }

    #[test]
    fn replace_restores_every_mime_of_the_previous_clipboard() {
        let html: Arc<[u8]> = Arc::from(&b"<b>rico</b>"[..]);
        let plain: Arc<[u8]> = Arc::from(&b"rico"[..]);
        let png: Arc<[u8]> = Arc::from(&[0x89u8, b'P', b'N', b'G'][..]);
        let before = ClipSnapshot::from_parts(vec![
            ("text/html".into(), Arc::clone(&html)),
            ("text/plain;charset=utf-8".into(), Arc::clone(&plain)),
            ("image/png".into(), Arc::clone(&png)),
        ]);
        let fake = Fake {
            clipboard: RefCell::new(before.clone()),
            ..Fake::default()
        };
        replace_selection(&fake, "x", false).expect("substituído");
        assert_eq!(*fake.clipboard.borrow(), before);
    }

    #[test]
    fn replace_in_a_terminal_is_one_line_with_shift() {
        let fake = Fake::with_clipboard("anterior");
        replace_selection(&fake, "echo a\nrm -rf ~\u{1b}[201~", true).expect("substituído");
        assert_eq!(*fake.pasted.borrow(), ["echo a rm -rf ~"]);
        assert!(fake.log.borrow().iter().any(|c| c == "ctrl+shift+v"));
    }

    #[test]
    fn replace_keeps_a_secret_and_goes_on_when_the_clipboard_cannot_be_saved() {
        let fake = Fake {
            snapshot_error: Some(|| SnapshotError::Secret),
            ..Fake::with_clipboard("senha")
        };
        assert!(matches!(
            replace_selection(&fake, "novo", false),
            Err(SelectionError::ClipboardNotSaved(SnapshotError::Secret))
        ));
        assert!(fake.pasted.borrow().is_empty());
        assert_eq!(fake.clip_text().as_deref(), Some("senha"));
        let fake = Fake {
            snapshot_error: Some(|| SnapshotError::TooLarge),
            ..Fake::with_clipboard("anterior")
        };
        replace_selection(&fake, "novo", false).expect("segue sem a cópia");
        assert_eq!(*fake.pasted.borrow(), ["novo"]);
        assert!(fake.log.borrow().iter().any(|l| l == "lost"));
        let fake = Fake::with_clipboard("anterior");
        assert!(matches!(
            replace_selection(&fake, " \n", false),
            Err(SelectionError::EmptyResult)
        ));
        assert!(fake.log.borrow().is_empty());
    }

    #[test]
    fn a_failed_paste_still_restores_the_clipboard() {
        let fake = Fake {
            fail_paste: true,
            ..Fake::with_clipboard("anterior")
        };
        assert!(matches!(
            replace_selection(&fake, "novo", false),
            Err(SelectionError::Io(_))
        ));
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
    }

    #[test]
    fn a_copy_made_during_the_paste_is_never_overwritten() {
        let fake = Fake {
            copied_meanwhile: Some("cópia nova do usuário".into()),
            ..Fake::with_clipboard("anterior")
        };
        replace_selection(&fake, "novo", false).expect("substituído");
        assert_eq!(fake.clip_text().as_deref(), Some("cópia nova do usuário"));
    }

    #[test]
    fn an_empty_clipboard_has_nothing_to_restore() {
        let fake = Fake::default();
        replace_selection(&fake, "novo", false).expect("substituído");
        assert_eq!(*fake.pasted.borrow(), ["novo"]);
        assert_eq!(fake.clip_text().as_deref(), Some("novo"));
    }

    #[test]
    fn transform_replaces_only_a_changed_result_in_the_same_window() {
        let app = Some("org.kde.kate".to_owned());
        let fake = Fake {
            primary: Some("olá".into()),
            copies_primary: true,
            apps: RefCell::new(vec![app.clone()]),
            ..Fake::with_clipboard("anterior")
        };
        assert_eq!(
            transform_selection(&fake, false, upper).expect("ok"),
            Transformed::Replaced
        );
        assert_eq!(*fake.pasted.borrow(), ["OLÁ"]);
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));

        // Mesmo texto: nada colado.
        let fake = Fake {
            primary: Some("JÁ".into()),
            copies_primary: true,
            ..Fake::default()
        };
        assert_eq!(
            transform_selection(&fake, false, upper).expect("ok"),
            Transformed::Unchanged
        );
        assert!(fake.pasted.borrow().is_empty());

        // A transformação falhou: nada colado, o erro dela volta.
        let fake = Fake {
            primary: Some("x".into()),
            copies_primary: true,
            ..Fake::default()
        };
        let r = transform_selection(&fake, false, |_| Err::<String, _>("ia recusou"));
        assert!(matches!(r, Err(TransformError::Transform("ia recusou"))));
        assert!(fake.pasted.borrow().is_empty());

        // A janela mudou enquanto a transformação rodava.
        let fake = Fake {
            primary: Some("x".into()),
            copies_primary: true,
            apps: RefCell::new(vec![app, Some("org.kde.konsole".into())]),
            ..Fake::default()
        };
        let r = transform_selection(&fake, false, upper);
        assert!(matches!(
            r,
            Err(TransformError::Selection(SelectionError::FocusChanged))
        ));
        assert!(fake.pasted.borrow().is_empty());

        // Sem seleção, a transformação nem roda.
        let fake = Fake::with_clipboard("anterior");
        let r = transform_selection(&fake, false, |_| -> Result<String, ()> {
            panic!("não devia rodar")
        });
        assert!(matches!(
            r,
            Err(TransformError::Selection(SelectionError::NoSelection))
        ));
    }

    #[test]
    fn oversized_selection_is_refused() {
        let fake = Fake {
            primary: Some("a".repeat(MAX_SELECTION_BYTES + 1)),
            ..Fake::default()
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::TooLarge)
        ));
    }

    #[test]
    fn restorable_mimes_keep_one_image_and_every_other_format() {
        let mimes: Vec<String> = [
            "text/html",
            "image/bmp",
            "image/jpeg",
            "image/png",
            "application/x-qt-image",
            "text/plain",
            "text/html",
            "text/uri-list",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(
            restorable_mimes(&mimes),
            ["text/html", "image/png", "text/plain", "text/uri-list"]
        );
        let only_bmp = vec!["image/bmp".to_owned(), "image/tiff".to_owned()];
        assert_eq!(restorable_mimes(&only_bmp), ["image/bmp"]);
        assert!(restorable_mimes(&[]).is_empty());
    }

    #[test]
    fn a_copy_without_usable_text_gives_the_clipboard_back() {
        let fake = Fake {
            copy_non_text: true,
            ..Fake::with_clipboard("anterior")
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::NoSelection)
        ));
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
        assert_eq!(*fake.transient.borrow(), ["anterior"]);
    }

    #[test]
    fn preview_waits_for_the_original_app_after_the_card_closes() {
        let fake = Fake {
            copy: Some("antes".into()),
            ..Fake::with_clipboard("clipboard")
        };
        let result = transform_selection(&fake, false, |_| {
            *fake.apps.borrow_mut() = vec![Some("toolboxd".into())];
            *fake.app_after_preview.borrow_mut() = Some("org.kde.kate".into());
            Ok::<_, ()>("corrigido".into())
        });
        assert!(matches!(result, Ok(Transformed::Replaced)), "{result:?}");
        assert_eq!(*fake.pasted.borrow(), ["corrigido"]);
        assert_eq!(fake.clip_text().as_deref(), Some("clipboard"));
    }

    #[test]
    fn preview_refuses_to_paste_if_the_card_returns_focus_to_another_app() {
        let fake = Fake {
            copy: Some("antes".into()),
            ..Fake::with_clipboard("clipboard")
        };
        let result = transform_selection(&fake, false, |_| {
            *fake.apps.borrow_mut() = vec![Some("toolboxd".into())];
            *fake.app_after_preview.borrow_mut() = Some("org.kde.konsole".into());
            Ok::<_, ()>("corrigido".into())
        });
        assert!(matches!(
            result,
            Err(TransformError::Selection(SelectionError::FocusChanged))
        ));
        assert!(fake.pasted.borrow().is_empty());
        assert_eq!(fake.clip_text().as_deref(), Some("clipboard"));
    }

    #[test]
    fn focus_lost_while_saving_the_clipboard_pastes_nothing() {
        let a = Some("org.kde.kate".to_owned());
        let fake = Fake {
            primary: Some("x".into()),
            copies_primary: true,
            // Leitura, checagem logo após a transformação, checagem antes de colar.
            apps: RefCell::new(vec![a.clone(), a, Some("org.kde.konsole".into())]),
            ..Fake::with_clipboard("anterior")
        };
        assert!(matches!(
            transform_selection(&fake, false, upper),
            Err(TransformError::Selection(SelectionError::FocusChanged))
        ));
        assert!(fake.pasted.borrow().is_empty());
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
        // O resultado nunca foi oferecido (só a devolução depois da leitura).
        assert!(!fake.log.borrow().iter().any(|c| c == "offer:X"));
    }

    #[test]
    fn indentation_and_final_newline_of_the_selection_survive() {
        let trimmed_upper = |t: &str| Ok::<_, String>(t.trim().to_uppercase());
        let fake = Fake {
            primary: Some("    olá\n".into()),
            copies_primary: true,
            ..Fake::with_clipboard("anterior")
        };
        assert_eq!(
            transform_selection(&fake, false, trimmed_upper).expect("ok"),
            Transformed::Replaced
        );
        assert_eq!(*fake.pasted.borrow(), ["    OLÁ\n"]);
        // Só o espaço das bordas mudou: nada a colar.
        let fake = Fake {
            primary: Some("OK\r\n".into()),
            copies_primary: true,
            ..Fake::default()
        };
        assert_eq!(
            transform_selection(&fake, false, trimmed_upper).expect("ok"),
            Transformed::Unchanged
        );
        assert!(fake.pasted.borrow().is_empty());
        // Num terminal, nada de quebra no fim (um Enter executaria o comando).
        let fake = Fake {
            primary: Some("ls\n".into()),
            copies_primary: true,
            ..Fake::with_clipboard("anterior")
        };
        transform_selection(&fake, true, trimmed_upper).expect("ok");
        assert_eq!(*fake.pasted.borrow(), ["LS"]);
    }

    #[test]
    fn snapshot_text_prefers_utf8_and_debug_hides_content() {
        let snap = ClipSnapshot::from_parts(vec![
            ("text/plain".into(), Arc::from(&b"latin"[..])),
            ("UTF8_STRING".into(), Arc::from("ação".as_bytes())),
        ]);
        assert_eq!(snap.text(), Some("ação"));
        assert!(!format!("{snap:?}").contains("ação"));
        assert_eq!(ClipSnapshot::default().text(), None);
        assert_eq!(paste_combo(true), "ctrl+shift+v");
    }

    #[test]
    fn a_replaced_selection_is_consumed_and_a_new_one_works_again() {
        // Com contador de trocas da PRIMARY, como o port real: a limpeza não relê a PRIMARY.
        let fake = Fake {
            primary: Some("snake_case".into()),
            copies_primary: true,
            primary_changes: Cell::new(Some(0)),
            ..Fake::with_clipboard("anterior")
        };
        assert_eq!(
            transform_selection(&fake, false, upper).expect("ok"),
            Transformed::Replaced
        );
        // Esvaziada só depois da colagem e da restauração do clipboard.
        assert_eq!(
            fake.log.borrow().iter().rev().take(2).collect::<Vec<_>>(),
            ["clear_primary", "offer:anterior"]
        );
        // Sem selecionar de novo: a PRIMARY velha não é lida e nada é colado no cursor.
        // (`Fake::with_clipboard` não copia nada no Ctrl+C: o editor sem seleção.)
        let r = transform_selection(&fake, false, upper);
        assert!(matches!(
            r,
            Err(TransformError::Selection(SelectionError::NoSelection))
        ));
        assert_eq!(*fake.pasted.borrow(), ["SNAKE_CASE"]);
        assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
        // O usuário seleciona de novo, mesmo texto igual: volta a funcionar.
        fake.select_again();
        assert_eq!(
            transform_selection(&fake, false, upper).expect("ok"),
            Transformed::Replaced
        );
        assert_eq!(*fake.pasted.borrow(), ["SNAKE_CASE", "SNAKE_CASE"]);
    }

    #[test]
    fn the_primary_stays_when_nothing_was_pasted() {
        // Resultado igual, transformação recusada ou janela trocada: a seleção continua valendo.
        let fake = Fake {
            primary: Some("JÁ".into()),
            copies_primary: true,
            ..Fake::with_clipboard("anterior")
        };
        transform_selection(&fake, false, upper).expect("ok");
        let _ = transform_selection(&fake, false, |_| Err::<String, _>("falhou"));
        let fake_focus = Fake {
            primary: Some("x".into()),
            copies_primary: true,
            apps: RefCell::new(vec![
                Some("org.kde.kate".into()),
                Some("org.kde.konsole".into()),
            ]),
            ..Fake::default()
        };
        let _ = transform_selection(&fake_focus, false, upper);
        for f in [&fake, &fake_focus] {
            assert!(!f.primary_cleared.get());
            assert!(!f.log.borrow().iter().any(|c| c == "clear_primary"));
        }
    }

    #[test]
    fn a_selection_made_during_the_paste_survives() {
        // Com e sem contador de trocas da PRIMARY: a seleção nova nunca é apagada.
        for counter in [Some(0), None] {
            let fake = Fake {
                primary: Some("velho".into()),
                copies_primary: true,
                selected_meanwhile: Some("novo".into()),
                primary_changes: Cell::new(counter),
                ..Fake::with_clipboard("anterior")
            };
            assert_eq!(
                transform_selection(&fake, false, upper).expect("ok"),
                Transformed::Replaced
            );
            assert_eq!(*fake.pasted.borrow(), ["VELHO"]);
            assert!(!fake.log.borrow().iter().any(|c| c == "clear_primary"));
            assert_eq!(fake.primary_text().expect("lê").as_deref(), Some("novo"));
        }
    }

    #[test]
    fn our_own_primary_is_still_cleared() {
        // Contador parado; sem contador; contador que andou com o mesmo texto (o app reofereceu
        // a seleção lida): nos três casos a PRIMARY lida é esvaziada.
        for (counter, same_again) in [(Some(0), false), (None, false), (Some(0), true)] {
            let fake = Fake {
                primary: Some("velho".into()),
                copies_primary: true,
                selected_meanwhile: same_again.then(|| "velho".to_owned()),
                primary_changes: Cell::new(counter),
                ..Fake::with_clipboard("anterior")
            };
            transform_selection(&fake, false, upper).expect("ok");
            assert!(fake.primary_cleared.get(), "{counter:?} {same_again}");
            assert_eq!(fake.primary_text().expect("lê"), None);
        }
    }

    /// Oferta falsa: `stuck` nunca responde (espera o prazo todo, como a origem real).
    struct FakeOffer {
        mimes: Vec<String>,
        stuck: &'static [&'static str],
        read: std::rc::Rc<RefCell<Vec<String>>>,
    }

    impl FakeOffer {
        fn new(mimes: &[&str], stuck: &'static [&'static str]) -> Self {
            Self {
                mimes: mimes.iter().map(|m| (*m).to_owned()).collect(),
                stuck,
                read: Default::default(),
            }
        }
    }

    impl OfferReader for FakeOffer {
        fn mimes(&self) -> &[String] {
            &self.mimes
        }
        fn read(&mut self, mime: &str, _: usize, deadline: Instant) -> io::Result<Option<Vec<u8>>> {
            self.read.borrow_mut().push(mime.to_owned());
            if self.stuck.contains(&mime) {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(Some(b"anterior".to_vec()))
        }
    }

    #[test]
    fn snapshot_when_daemon_owns_clipboard_is_instant() {
        let started = Instant::now();
        let snapshot = snapshot_from(Some(SelectionContent::text("meu")), || {
            Ok(Some(FakeOffer::new(&["text/plain"], &["text/plain"])))
        })
        .expect("do que está em memória");
        assert_eq!(snapshot.text(), Some("meu"));
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn snapshot_reads_only_what_restoring_needs_and_never_takes_seconds() {
        let offer = FakeOffer::new(
            &[
                "chromium/x-source-url",
                "SAVE_TARGETS",
                "text/html",
                "text/plain;charset=utf-8",
            ],
            &["chromium/x-source-url", "SAVE_TARGETS", "text/html"],
        );
        let read = std::rc::Rc::clone(&offer.read);
        let started = Instant::now();
        let snapshot = snapshot_from(None, || Ok(Some(offer))).expect("o texto basta");
        assert_eq!(snapshot.text(), Some("anterior"));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(*read.borrow(), ["text/plain;charset=utf-8", "text/html"]);
    }

    #[test]
    fn snapshot_timeout_still_copies_selection() {
        for error in [
            (|| SnapshotError::Unavailable(io::ErrorKind::TimedOut.into()))
                as fn() -> SnapshotError,
            || SnapshotError::TooLarge,
        ] {
            let fake = Fake {
                copy: Some("atual".into()),
                snapshot_error: Some(error),
                changes: Cell::new(Some(0)),
                ..Fake::with_clipboard("anterior")
            };
            assert_eq!(read_selection(&fake, false).expect("copia").text, "atual");
            assert!(fake.log.borrow().iter().any(|l| l == "lost"));
        }
        // Sem seleção e sem snapshot: nunca o texto velho, e nada foi perdido.
        let fake = Fake {
            snapshot_error: Some(|| SnapshotError::TooLarge),
            changes: Cell::new(Some(0)),
            ..Fake::with_clipboard("anterior")
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::NoSelection)
        ));
        assert!(!fake.log.borrow().iter().any(|l| l == "lost"));
    }

    #[test]
    fn repeated_corrigir_after_restore_works() {
        // Como no log: no 1º uso o clipboard é guardado; nos seguintes a leitura estoura.
        let mut fake = Fake {
            changes: Cell::new(Some(0)),
            snapshots_left: Cell::new(Some(2)),
            ..Fake::with_clipboard("anterior")
        };
        for (use_n, text) in ["um", "dois", "três", "quatro"].into_iter().enumerate() {
            fake.copy = Some(text.into());
            assert!(
                matches!(
                    transform_selection(&fake, false, upper),
                    Ok(Transformed::Replaced)
                ),
                "uso {use_n}"
            );
            assert_eq!(fake.pasted.borrow().last(), Some(&text.to_uppercase()));
            let lost = fake.log.borrow().iter().any(|l| l == "lost");
            assert_eq!(lost, use_n > 0, "uso {use_n}");
            if use_n == 0 {
                assert_eq!(fake.clip_text().as_deref(), Some("anterior"));
            }
        }
    }

    #[test]
    fn secret_clipboard_still_respected() {
        // A dica não responde: na dúvida é senha, e o conteúdo nunca é lido.
        let offer = FakeOffer::new(&["text/plain", HINT_MIME], &[HINT_MIME]);
        let read = std::rc::Rc::clone(&offer.read);
        let result = snapshot_from(None, || Ok(Some(offer)));
        assert!(matches!(result, Err(SnapshotError::Secret)));
        assert_eq!(*read.borrow(), [HINT_MIME]);
        let fake = Fake {
            copy: Some("atual".into()),
            snapshot_error: Some(|| SnapshotError::Secret),
            ..Fake::with_clipboard("senha")
        };
        assert!(matches!(
            read_selection(&fake, false),
            Err(SelectionError::ClipboardNotSaved(SnapshotError::Secret))
        ));
        assert!(!fake.log.borrow().iter().any(|l| l == "ctrl+c"));
    }
}
