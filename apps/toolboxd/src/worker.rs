//! Thread de trabalho: tudo o que pode demorar (Handy, ações) roda aqui, em fila e um de cada
//! vez, nunca no laço principal nem no de captura. Um `toggle` do Handy pode levar segundos.
//!
//! Erros viram `DaemonEvent::IntegrationError` só com o tipo da ação e o tipo do erro: nunca o
//! comando, a URL, o combo nem o texto ditado.
//!
//! Ditado com modo (D12): a fila de sessões ([`Sessions`]) só recebe uma sessão depois de um
//! toggle de início **bem-sucedido**; a parada a marca e o cancelamento a descarta. Enquanto uma
//! reescrita roda, o Handy está processando e um novo ditado é recusado (com aviso na bandeja):
//! o `StopDictation` do mesmo gesto também é ignorado, para não virar um início. Um
//! `StopDictation` sem gravação em curso (o menu já parou, o início falhou) não faz nada: um
//! toggle ali abriria o microfone. Cada `StartDictation` devolve ao laço
//! `DaemonEvent::DictationStart` com o resultado, para ele esquecer um ditado que não começou.
//! Um início que falha cancela no Handy (o estado dele ficou incerto) e esvazia a fila de
//! sessões.
//!
//! Janela do histórico de clipboard (`crate::clip_ui`): a ação `clipboard_history` abre a
//! janela e os eventos dela voltam a esta fila ([`Job::ClipWindow`]); colar usa o teclado
//! virtual daqui. Por causa do repasse desses eventos, a fila termina com [`Job::Shutdown`]
//! (enviado por [`Worker::finish`]) e não só com o fim dos remetentes.

use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use toolbox_core::dictation::{DictationTarget, WindowTarget};
use toolbox_core::snippets::Snippet;
use toolbox_core::{Action, DaemonEvent, DictationMode};
use toolbox_linux::clip_window::{ClipWindowEvent, HANDY_UNAVAILABLE_MSG};
use toolbox_linux::clipboard::SeqEvent;
use toolbox_linux::focus::{FOCUS_TIMEOUT, FocusGate, FocusedKeys, MENU_KEYBOARD};
use toolbox_linux::handy::{Handy, HandyResynced};
use toolbox_linux::handy_log::HandyLog;
use toolbox_linux::keyboard::KeySink;
use toolbox_linux::overlay::PillOutcome;

use crate::clip_ui::ClipUi;
use crate::text_tools::TextTools;

/// Callback de retorno do início de gravação de uma janela (Debug opaco).
#[derive(Clone)]
pub struct WindowStartReply(pub Arc<dyn Fn(Result<(), String>) + Send + Sync>);

impl std::fmt::Debug for WindowStartReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WindowStartReply")
    }
}

/// Um pedido para a thread de trabalho.
#[derive(Debug)]
pub enum Job {
    StartDictation(DictationMode),
    /// O log confirmou as primeiras amostras desta gravação.
    DictationReady(u64),
    /// Parar com o mesmo modo que começou; se falhar, cancelar.
    StopDictation(DictationMode),
    CancelDictation,
    /// Inicia gravação pelo Handy destinada a uma janela do ToolBox (não cola).
    StartWindowDictation {
        target: WindowTarget,
        on_started: WindowStartReply,
    },
    /// Encerra a gravação da janela (segundo clique no microfone).
    StopWindowDictation(WindowTarget),
    /// Cancela a gravação da janela (cartão fechado durante a gravação).
    CancelWindowDictation(WindowTarget),
    /// O próprio Handy encerrou a gravação de uma janela antes do segundo clique.
    WindowDictationEndedByHandy(WindowTarget),
    DictationOriginal(crate::dictation::OriginalPaste),
    Run(Action),
    /// Escolha que o laço resolve sozinho (o ditado do menu ou do `ctl`), lembrada para o
    /// "Repetir".
    Remember(Action),
    /// Evento da janela do histórico de clipboard (colar, favoritar, fechar).
    ClipWindow(ClipWindowEvent),
    /// Cancela a sequência e limpa o histórico antes de tratar outra colagem.
    ClipClear,
    /// Resposta da pílula "Colar o próximo" (clique, "×" ou prazo). Não vira "última ação".
    SeqPill {
        seq: u64,
        outcome: PillOutcome,
    },
    /// Aviso do clipboard sobre o item oferecido pela sequência (colado ou substituído).
    SeqClip {
        seq: u64,
        event: SeqEvent,
    },
    /// Temas resolvidos no início ou na recarga (o geral, os outros citados nos menus e a
    /// preferência do histórico, `clipboard.theme`), aplicados em ordem com as aberturas.
    ClipTheme(
        Box<toolbox_core::theme::Theme>,
        Arc<[toolbox_core::theme::Theme]>,
        Option<Box<toolbox_core::theme::Theme>>,
    ),
    /// Frases prontas em vigor (início e recarga), em ordem com os pedidos.
    Snippets(Arc<[Snippet]>),
    /// Tema das pílulas e das janelas dos trabalhos que vêm depois na fila (o do gesto que
    /// os criou: item, gaveta, botão ou geral). Vai na fila para valer na ordem dos trabalhos,
    /// e não na hora em que a thread os alcança.
    PillTheme(crate::activity::PillTheme),
    /// Fim da fila (ver [`Worker::finish`]).
    Shutdown,
}

/// Aviso de "Repetir" sem nenhuma ação repetível desde a partida.
/// Atalho do menu descartado porque o teclado não voltou ao app.
pub const KEYS_WITHOUT_FOCUS: &str = "Atalho não enviado: o menu ainda tinha o teclado";
pub const NOTHING_TO_REPEAT: &str = "Nada para repetir ainda — use uma ação do menu primeiro";

/// Aviso de uma ação `snippet` cujo nome não existe mais.
pub const SNIPPET_MISSING: &str = "Frase não encontrada";

/// O que a thread sabe fazer (o real usa Handy + teclado virtual; os testes, um falso).
pub trait Backend: Send + 'static {
    /// Temas em vigor ([`Job::ClipTheme`]): o geral, os outros citados nos menus e a
    /// preferência do histórico.
    fn set_clip_theme(
        &mut self,
        _general: &toolbox_core::theme::Theme,
        _others: &Arc<[toolbox_core::theme::Theme]>,
        _history: Option<&toolbox_core::theme::Theme>,
    ) {
    }
    /// Tema das pílulas e das janelas dos próximos trabalhos ([`Job::PillTheme`]).
    fn set_pill_theme(&mut self, _theme: crate::activity::PillTheme) {}
    /// Abre a lista de frases; com `ask`, já nas perguntas daquela frase.
    fn snippets_open(
        &mut self,
        _jobs: &Sender<Job>,
        _snippets: &[Snippet],
        _ask: Option<&str>,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "janela de frases indisponível",
        ))
    }
    /// Expande e cola a frase. Só dispara, como `text_ai`.
    fn snippet_paste(&mut self, _text: &str, _answers: Vec<String>) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "frases prontas indisponíveis",
        ))
    }
    /// Aviso curto na pílula. O texto é sempre fixo do ToolBox.
    fn notice(&mut self, _text: &str) {}
    fn toggle(&mut self, mode: DictationMode) -> io::Result<Option<HandyLog>>;
    fn cancel(&mut self) -> io::Result<()>;
    /// Presunção local: o último toggle bem-sucedido começou uma gravação.
    fn recording(&self) -> bool;
    /// Marca o Handy como parado quando ele mesmo encerrou uma gravação de janela.
    fn mark_handy_idle(&mut self) {}
    fn run(&mut self, action: &Action) -> io::Result<()>;
    fn file_tool(&mut self, action: &Action, _events: &Sender<DaemonEvent>) -> io::Result<()> {
        self.run(action)
    }
    fn capture_tool(&mut self, action: &Action, _events: &Sender<DaemonEvent>) -> io::Result<()> {
        self.run(action)
    }
    /// Abre a janela do histórico de clipboard; os eventos dela chegam por `jobs` como
    /// [`Job::ClipWindow`].
    fn clip_open(&mut self, _jobs: &Sender<Job>) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "janela do clipboard indisponível",
        ))
    }
    /// Trata um evento da janela; as falhas vão para `report`.
    fn clip_event(
        &mut self,
        _ev: ClipWindowEvent,
        _report: &mut dyn FnMut(&'static str, &io::Error),
    ) {
    }
    fn paste_dictation_original(&mut self, _original: &crate::dictation::OriginalPaste) {}
    fn clip_clear(&mut self) {}
    /// A janela do histórico ou das frases fechou: solta o pedido do modo mouse do controle.
    fn clip_released(&mut self) {}
    fn seq_deadline(&self) -> Option<Instant> {
        None
    }
    fn expire_seq(&mut self, _now: Instant) {}
    /// Encerra a sequência de colagem e devolve o clipboard de antes.
    fn seq_end(&mut self) {}
    /// Leva 3: ação `paste_next`.
    fn paste_next(&mut self, _report: &mut dyn FnMut(&'static str, &io::Error)) {}
    /// Leva 3: resposta da pílula da sequência.
    fn seq_pill(
        &mut self,
        _seq: u64,
        _outcome: PillOutcome,
        _report: &mut dyn FnMut(&'static str, &io::Error),
    ) {
    }
    fn seq_clip(
        &mut self,
        _seq: u64,
        _event: SeqEvent,
        _report: &mut dyn FnMut(&'static str, &io::Error),
    ) {
    }
    /// Fase 3, Task 1: IA no texto selecionado. Só dispara: o pedido roda numa thread própria.
    fn text_ai(
        &mut self,
        _op: toolbox_core::action::TextAiOp,
        _instruction: Option<&str>,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "texto com IA indisponível",
        ))
    }
    /// "Pedir à IA". Com `repeat`, reaproveita o último pedido. Só dispara, como `text_ai`.
    fn ask_ai(&mut self, _repeat: bool) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "texto com IA indisponível",
        ))
    }
    /// Fase 3, Task 2: ferramentas de texto sem IA. Só dispara, como `text_ai`.
    fn transform(
        &mut self,
        _op: toolbox_core::transform::TransformOp,
        _length: Option<u32>,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "ferramentas de texto indisponíveis",
        ))
    }
    /// Estúdio: lê a seleção e abre a janela `toolbox-studio`.
    fn studio(
        &mut self,
        _open: &toolbox_core::action::StudioOpen,
        _tool: Option<&str>,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Estúdio indisponível",
        ))
    }
    /// Leva 2, Task 3: "Colar como…". Só dispara, como `transform`.
    fn paste_as(&mut self, _format: toolbox_core::action::PasteFormat) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Colar como indisponível",
        ))
    }
    /// Leva 2, Task 3: controle de mídia via MPRIS (e volume). Devolve `Ok(Some(aviso))` quando
    /// não há player aberto.
    fn media(&mut self, _op: toolbox_core::action::MediaOp) -> io::Result<Option<&'static str>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "controle de mídia indisponível",
        ))
    }
}

/// Ação genérica do menu (atalho, programa, ditado): um atalho só sai com o foco de volta ao
/// app. Vale também para a tecla do item e para o "Repetir".
fn run_after_focus(
    action: &Action,
    keys: &(dyn KeySink + Sync),
    handy: &mut Handy,
    gate: &FocusGate,
    timeout: Duration,
) -> io::Result<()> {
    let keys = FocusedKeys {
        keys,
        gate,
        timeout,
    };
    toolbox_linux::actions::run(action, &keys, handy)
}

/// Teclado das ações de mídia. O volume é a exceção ao foco: o menu fica aberto (e com o
/// teclado) enquanto ele é repetido, e a tecla de volume é atalho global do compositor.
fn media_keys<'a>(
    op: toolbox_core::action::MediaOp,
    raw: &'a dyn KeySink,
    gated: &'a dyn KeySink,
) -> &'a dyn KeySink {
    if op.is_volume() { raw } else { gated }
}

/// Fila de sessões do ditado, compartilhada com o hook (ver `dictation::Dictation`).
pub trait Sessions: Send + 'static {
    /// Provedor da reescrita em andamento; `Some` = recusar novos ditados.
    fn busy(&self) -> Option<String>;
    /// Um ditado foi recusado por causa da reescrita via `provider`.
    fn refused(&self, provider: &str);
    fn preparing(&self) {}
    fn start_failed(&self, _notice: &'static str) {}
    /// Prepara o modo "Editar por voz": lê a seleção no app em foco antes de iniciar o Handy.
    /// `Err(aviso)`: não inicia a gravação, cancela o Handy e mostra `aviso` na pílula.
    fn prepare_voice_edit(&self) -> Result<toolbox_core::dictation::VoiceSelection, &'static str> {
        Err(crate::dictation::VOICE_EDIT_NO_CLIPBOARD)
    }
    /// O comando de início foi aceito pelo Handy.
    fn started(&self, mode: DictationMode);
    /// O comando de início foi aceito pelo Handy, com a seleção do modo "Editar por voz".
    fn started_with_selection(
        &self,
        mode: DictationMode,
        _selection: Option<toolbox_core::dictation::VoiceSelection>,
    ) {
        self.started(mode);
    }
    /// O receptor da janela `target` ainda está ativo?
    fn window_target_active(&self, _target: WindowTarget) -> bool {
        true
    }
    /// Há uma sessão (gravando ou parada/processando) ainda não descartada para `target`?
    fn has_window_session(&self, _target: WindowTarget) -> bool {
        false
    }
    /// Arma o marcador de destino de janela antes de acionar o Handy (evita fallback de colagem
    /// em falha de transporte do socket do hook).
    fn prepare_window_marker(&self) {}
    /// O comando de início foi aceito pelo Handy para entregar o texto à janela `target`.
    fn started_window(&self, _target: WindowTarget) {}
    /// Marca a sessão da janela `target` como descartada (preservando a supressão de hook tardio).
    fn cancel_window(&self, _target: WindowTarget) -> bool {
        false
    }
    /// Remove a sessão de `target` quando o Handy não iniciou ou já encerrou sem fala.
    fn drop_window(&self, _target: WindowTarget) -> bool {
        false
    }
    /// Destino da sessão atualmente gravando, se houver.
    fn active_target(&self) -> Option<DictationTarget> {
        None
    }
    /// O log confirmou as primeiras amostras do microfone.
    fn recording_confirmed(&self) {}
    /// Toggle de parada bem-sucedido.
    fn stopped(&self);
    /// Gravação cancelada (ou o Handy ressincronizado): nenhum texto pendente vai chegar, a
    /// fila esvazia.
    fn cancelled(&self);
}

/// Backend real: `Handy`, `actions::run` e a janela do histórico de clipboard.
#[derive(Debug)]
pub struct Real<K: KeySink + std::fmt::Debug> {
    pub handy: Handy,
    pub keys: K,
    pub clip: ClipUi,
    pub clip_transient: Option<crate::clip_service::ClipTransient>,
    /// Fase 3, Task 1: ação `text_ai`.
    pub text: TextTools,
    pub file_notices: crate::clip_ui::NoticeSlot,
    pub capture: toolbox_linux::capture::CaptureTools,
    /// Pílula e ícone de "processando" das ferramentas de arquivos; também mostra o resultado
    /// das capturas (conta-gotas, OCR, print).
    pub activity: crate::activity::Activity,
    /// Leva 2, Task 3: controle de mídia MPRIS2 (guarda o último player ativo).
    pub media: toolbox_linux::media::MediaController,
    /// Tema das janelas conforme quem as abre ([`crate::window_theme`]).
    pub window_themes: crate::window_theme::WindowThemes,
}

impl<K: KeySink + std::fmt::Debug> Real<K> {
    /// Tema de quem abre agora nas próximas aberturas de todas as janelas.
    fn apply_opening_theme(&mut self) {
        let themes = &self.window_themes;
        let opener = themes.opener().clone();
        let theme = themes.current().clone();
        self.clip
            .set_opening_theme(themes.current_history(), opener.clone());
        self.capture.set_opening_theme(&theme, opener);
        // O cartão da prévia e o do "Pedir à IA" leem o tema ao começar o pedido.
        self.text.set_theme(&theme);
    }
}

impl<K: KeySink + Sync + std::fmt::Debug + 'static> Backend for Real<K> {
    fn set_clip_theme(
        &mut self,
        general: &toolbox_core::theme::Theme,
        others: &Arc<[toolbox_core::theme::Theme]>,
        history: Option<&toolbox_core::theme::Theme>,
    ) {
        self.window_themes
            .set_catalog(general.clone(), Arc::clone(others), history.cloned());
        // As janelas já abertas ficam no tema de quem as abriu, resolvido nos temas novos: o
        // histórico (ou as frases) pela origem dele, e cada imagem fixada pela dela.
        let open = self
            .window_themes
            .resolve_history(self.clip.window_origin())
            .clone();
        self.clip.set_window_theme(&open);
        self.capture.set_pin_themes(general, others);
        self.apply_opening_theme();
    }
    fn set_pill_theme(&mut self, theme: crate::activity::PillTheme) {
        // O ditado e o texto com IA guardam cópias da mesma atividade: valem para eles também.
        self.activity.set_theme(theme.clone());
        // As janelas que os próximos trabalhos abrirem ficam no tema do mesmo gesto; as já
        // abertas não mudam.
        if self.window_themes.set_opener(theme) {
            self.apply_opening_theme();
        }
    }
    fn notice(&mut self, text: &str) {
        self.activity.inform(text.to_owned());
    }
    fn toggle(&mut self, mode: DictationMode) -> io::Result<Option<HandyLog>> {
        self.handy.toggle_observed(mode)
    }
    fn cancel(&mut self) -> io::Result<()> {
        self.handy.cancel()
    }
    fn recording(&self) -> bool {
        self.handy.is_recording()
    }
    fn mark_handy_idle(&mut self) {
        self.handy.mark_idle();
    }
    fn run(&mut self, action: &Action) -> io::Result<()> {
        run_after_focus(
            action,
            &self.keys,
            &mut self.handy,
            &MENU_KEYBOARD,
            FOCUS_TIMEOUT,
        )
    }
    fn file_tool(&mut self, action: &Action, events: &Sender<DaemonEvent>) -> io::Result<()> {
        let notices = self.file_notices.clone();
        let events = events.clone();
        // A guarda vai junto com o callback: cai no fim do lote, ou já aqui se o lote nem
        // começar (o callback descartado), ou num pânico da thread.
        // O lote termina em outra thread, talvez depois de outros trabalhos: o tema fica fixo.
        let activity = self.activity.pinned();
        let busy = activity.begin(crate::activity::FILES, true);
        let clipboard = self.capture.clone();
        let started = toolbox_linux::file_tools::spawn(action.clone(), move |result| {
            let _busy = busy;
            let (text, attention) = match result {
                Ok(toolbox_linux::file_tools::FileOutcome::Files(report)) => {
                    if report.failed != 0 {
                        tracing::warn!(
                            source = "file_tools",
                            written = report.written,
                            failed = report.failed,
                            "lote de arquivos concluído com falhas"
                        );
                        let _ = events.send(DaemonEvent::IntegrationError {
                            source: "file_tools",
                            message: format!("{} arquivo(s) recusado(s) no lote", report.failed),
                        });
                    } else {
                        tracing::info!(
                            source = "file_tools",
                            written = report.written,
                            "arquivos criados ao lado dos originais"
                        );
                    }
                    // A pílula diz onde ficou (com o nome do primeiro arquivo); o log, não.
                    activity.inform(report.pill_text());
                    (report.notice(), report.failed != 0)
                }
                Ok(toolbox_linux::file_tools::FileOutcome::ClipImage { mime, data, notice }) => {
                    let bytes = data.len();
                    let content = toolbox_linux::clipboard::SelectionContent::image(
                        mime,
                        std::sync::Arc::from(data),
                    );
                    match clipboard.offer(content) {
                        Ok(()) => {
                            tracing::info!(
                                source = "file_tools",
                                mime,
                                bytes,
                                "imagem do clipboard processada e copiada"
                            );
                            activity.inform(notice.clone());
                            (notice, false)
                        }
                        Err(e) => {
                            tracing::warn!(source = "file_tools", kind = ?e.kind(), "clipboard recusou a imagem processada");
                            let message = "a imagem foi processada, mas o clipboard não a aceitou";
                            let _ = events.send(DaemonEvent::IntegrationError {
                                source: "file_tools",
                                message: message.into(),
                            });
                            activity.fail(format!("Arquivos: {message}"));
                            (format!("Arquivos: {message}"), true)
                        }
                    }
                }
                Err(message) => {
                    tracing::warn!(source = "file_tools", "ferramenta de arquivos falhou");
                    let _ = events.send(DaemonEvent::IntegrationError {
                        source: "file_tools",
                        message: message.clone(),
                    });
                    activity.fail(format!("Arquivos: {message}"));
                    (format!("Arquivos: {message}"), true)
                }
            };
            notices.notice(Some(toolbox_linux::tray::Notice { text, attention }));
        });
        if let Err(e) = &started {
            self.file_notices.notice(Some(toolbox_linux::tray::Notice {
                text: format!("Arquivos: {e}"),
                attention: true,
            }));
        }
        started
    }
    fn capture_tool(&mut self, action: &Action, events: &Sender<DaemonEvent>) -> io::Result<()> {
        let events = events.clone();
        let activity = self.activity.pinned();
        let color = matches!(action, Action::PickColor { .. });
        // O indicador do OCR é guardado pela captura ao aceitá-la: recusada (outra em
        // andamento), a que já roda segue com o dela.
        let progress = activity.clone();
        self.capture.set_ocr_progress(Arc::new(move || {
            Box::new(progress.begin(crate::activity::OCR, true)) as Box<dyn Send>
        }));
        let result = self.capture.spawn(action.clone(), move |result| {
            report_capture(result, color, &activity, &events);
        });
        if result.is_err() {
            self.activity.fail("Captura ocupada ou indisponível".into());
        }
        result
    }
    fn clip_open(&mut self, jobs: &Sender<Job>) -> io::Result<()> {
        self.clip.open(jobs)
    }
    fn snippets_open(
        &mut self,
        jobs: &Sender<Job>,
        snippets: &[Snippet],
        ask: Option<&str>,
    ) -> io::Result<()> {
        self.clip.open_snippets(jobs, snippets, ask)
    }
    fn snippet_paste(&mut self, text: &str, answers: Vec<String>) -> io::Result<()> {
        self.text.start_snippet(text.to_owned(), answers)
    }
    fn clip_event(
        &mut self,
        ev: ClipWindowEvent,
        report: &mut dyn FnMut(&'static str, &io::Error),
    ) {
        // O histórico confere o app e o portão do radial antes de enviar o atalho.
        self.clip.event(ev, &self.keys, report)
    }
    fn paste_dictation_original(&mut self, original: &crate::dictation::OriginalPaste) {
        original.paste(self.clip_transient.as_ref(), &self.keys, &self.activity);
    }
    fn clip_clear(&mut self) {
        self.clip.clear_history();
    }
    fn clip_released(&mut self) {
        self.clip.release_pad_mouse();
    }
    fn seq_deadline(&self) -> Option<Instant> {
        self.clip.seq_deadline()
    }
    fn expire_seq(&mut self, now: Instant) {
        self.clip.expire_seq(now);
    }
    fn paste_next(&mut self, report: &mut dyn FnMut(&'static str, &io::Error)) {
        self.clip.paste_next_live(&self.keys, report)
    }
    fn seq_pill(
        &mut self,
        seq: u64,
        outcome: PillOutcome,
        report: &mut dyn FnMut(&'static str, &io::Error),
    ) {
        self.clip.seq_pill_live(seq, outcome, &self.keys, report)
    }
    fn seq_end(&mut self) {
        self.clip.end_seq();
    }
    fn seq_clip(
        &mut self,
        seq: u64,
        event: SeqEvent,
        report: &mut dyn FnMut(&'static str, &io::Error),
    ) {
        self.clip.seq_clip(seq, event, report)
    }
    fn text_ai(
        &mut self,
        op: toolbox_core::action::TextAiOp,
        instruction: Option<&str>,
    ) -> io::Result<()> {
        self.text.start(op, instruction)
    }
    fn ask_ai(&mut self, repeat: bool) -> io::Result<()> {
        self.text.start_ask_ai(repeat)
    }
    fn transform(
        &mut self,
        op: toolbox_core::transform::TransformOp,
        length: Option<u32>,
    ) -> io::Result<()> {
        self.text.start_transform(op, length)
    }

    fn studio(
        &mut self,
        open: &toolbox_core::action::StudioOpen,
        tool: Option<&str>,
    ) -> io::Result<()> {
        self.text
            .start_studio(open.clone(), tool.map(str::to_owned))
    }
    fn paste_as(&mut self, format: toolbox_core::action::PasteFormat) -> io::Result<()> {
        self.text.start_paste_as(format)
    }
    fn media(&mut self, op: toolbox_core::action::MediaOp) -> io::Result<Option<&'static str>> {
        let gated = FocusedKeys {
            keys: &self.keys,
            gate: &MENU_KEYBOARD,
            timeout: FOCUS_TIMEOUT,
        };
        let keys = media_keys(op, &self.keys, &gated);
        Ok(self.media.execute(op, keys)?.notice())
    }
}

/// Desfecho de uma captura (conta-gotas, OCR, print) na pílula, e não mais na notificação:
/// sucesso = aviso informativo (no conta-gotas, com a amostra da cor e o código copiado);
/// cancelamento = aviso curto; falha = aviso âmbar e `IntegrationError`. O log nunca leva o
/// código da cor nem o texto reconhecido, só o tipo do desfecho.
fn report_capture(
    result: Result<toolbox_linux::capture::CaptureOutcome, toolbox_linux::capture::CaptureError>,
    color: bool,
    activity: &crate::activity::Activity,
    events: &Sender<DaemonEvent>,
) {
    use toolbox_linux::capture::CaptureError;
    match result {
        Ok(outcome) => match outcome.color {
            Some(rgb) => activity.inform_color(outcome.message, rgb),
            None => activity.inform(outcome.message),
        },
        Err(CaptureError::Cancelled) => activity.inform(
            if color {
                "Conta-gotas cancelado"
            } else {
                "Captura cancelada"
            }
            .into(),
        ),
        Err(e) => {
            tracing::warn!(source = "capture", color, "ferramenta de captura falhou");
            let _ = events.send(DaemonEvent::IntegrationError {
                source: "capture",
                message: e.message().into(),
            });
            let what = if color { "Conta-gotas" } else { "Captura" };
            activity.fail(format!("{what}: {}", e.message()));
        }
    }
}

/// Sem teclado virtual (uinput indisponível): ações `keys` falham com erro claro.
#[derive(Debug)]
pub struct NoKeyboard;

impl KeySink for NoKeyboard {
    fn send_combo(&self, _combo: &str) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "teclado virtual indisponível",
        ))
    }
}

/// Teclado virtual real ou nenhum, escolhido na partida.
#[derive(Debug)]
pub enum Keys {
    Virtual(toolbox_linux::keyboard::VirtualKeyboard),
    None(NoKeyboard),
}

impl Keys {
    /// Atalho segurado pelo botão (ver [`toolbox_linux::keyboard::VirtualKeyboard::hold`]).
    pub fn hold(&self, combo: &str) -> io::Result<()> {
        match self {
            Keys::Virtual(k) => k.hold(combo),
            Keys::None(k) => k.send_combo(combo),
        }
    }

    pub fn tap_held(&self, reverse: bool) -> io::Result<()> {
        match self {
            Keys::Virtual(k) => k.tap_held(reverse),
            Keys::None(_) => Ok(()),
        }
    }

    pub fn release_all(&self) -> io::Result<()> {
        match self {
            Keys::Virtual(k) => k.release_all(),
            Keys::None(_) => Ok(()),
        }
    }
}

impl KeySink for Keys {
    fn send_combo(&self, combo: &str) -> io::Result<()> {
        match self {
            Keys::Virtual(k) => k.send_combo(combo),
            Keys::None(k) => k.send_combo(combo),
        }
    }
}

/// O mesmo teclado virtual para a thread de trabalho e a do texto com IA (Fase 3, Task 1): o
/// `VirtualKeyboard` já serializa os combos.
#[derive(Debug, Clone)]
pub struct SharedKeys(pub Arc<Keys>);

impl KeySink for SharedKeys {
    fn send_combo(&self, combo: &str) -> io::Result<()> {
        self.0.send_combo(combo)
    }
}

/// Nome do tipo da ação, para logs sem conteúdo.
fn kind(a: &Action) -> &'static str {
    match a {
        Action::Launch { .. } => "launch",
        Action::OpenUrl { .. } => "open_url",
        Action::OpenPath { .. } => "open_path",
        Action::Keys { .. } => "keys",
        Action::Dictation { .. } => "dictation",
        Action::DictationCancel => "dictation_cancel",
        Action::ClipboardHistory => "clipboard_history",
        Action::PasteNext => "paste_next",
        // Fase 3, Task 1.
        Action::TextAi { .. } => "text_ai",
        Action::AskAi => "ask_ai",
        Action::Transform { .. } => "transform",
        Action::ImageTool { .. } => "image_tool",
        Action::PdfTool { .. } => "pdf_tool",
        Action::Screenshot { .. } => "screenshot",
        Action::PickColor { .. } => "pick_color",
        Action::Ocr { .. } => "ocr",
        Action::Studio { .. } => "studio",
        Action::Repeat => "repeat",
        Action::PadMouse => "pad_mouse",
        Action::Snippets => "snippets",
        Action::Snippet { .. } => "snippet",
        Action::PasteAs { .. } => "paste_as",
        Action::Media { .. } => "media",
        Action::PinRegion => "pin_region",
        Action::AskScreen => "ask_screen",
        Action::FocusWindow { .. } => "focus_window",
    }
}

fn report(events: &Sender<DaemonEvent>, source: &'static str, what: &str, e: &io::Error) {
    tracing::error!(source, what, kind = ?e.kind(), "falha na thread de trabalho");
    let _ = events.send(DaemonEvent::IntegrationError {
        source,
        message: format!("{what}: {:?}", e.kind()),
    });
}

/// Estado da thread de trabalho entre um job e outro.
struct Exec<B, S> {
    backend: B,
    sessions: S,
    /// O `StartDictation` do gesto atual foi recusado: o `StopDictation` dele não faz nada.
    refused_gesture: bool,
    recording_generation: u64,
    /// A própria fila, para a janela do clipboard devolver os eventos dela.
    jobs: Sender<Job>,
    /// Última ação repetível, para o "Repetir". Só em memória: nunca vai a disco.
    last: Option<Action>,
    snippets: Arc<[Snippet]>,
}

impl<B: Backend, S: Sessions> Exec<B, S> {
    /// Recusa um início enquanto há reescrita. `true` = recusado.
    fn refuse_start(&mut self) -> bool {
        match self.sessions.busy() {
            Some(provider) => {
                tracing::info!(provedor = %provider, "ditado recusado: reescrita em andamento");
                self.sessions.refused(&provider);
                true
            }
            None => false,
        }
    }

    /// Toggle já decidido; atualiza a fila pelo resultado. Se falhou, cancela: numa parada, o
    /// microfone não pode continuar gravando até o próximo gesto; num início, o estado do Handy
    /// ficou incerto (ele pode ter começado a gravar) e a fila não é mais confiável.
    fn toggle(&mut self, mode: DictationMode, events: &Sender<DaemonEvent>) {
        // O Handy salva, usa e devolve o clipboard por conta própria: com a sequência ativa ele
        // leria o item (contando como colagem) e o "devolveria" no lugar do de antes. Um
        // atalho do próprio Handy, fora do ToolBox, não passa por aqui.
        self.backend.seq_end();
        let was_recording = self.backend.recording();
        if !was_recording {
            self.sessions.preparing();
        }
        let voice_selection = if !was_recording && mode.is_voice_edit() {
            match self.sessions.prepare_voice_edit() {
                Ok(selection) => Some(selection),
                Err(notice) => {
                    self.sessions.start_failed(notice);
                    return;
                }
            }
        } else {
            None
        };
        match self.backend.toggle(mode) {
            Ok(log) if self.backend.recording() => {
                self.sessions.started_with_selection(mode, voice_selection);
                self.recording_generation = self.recording_generation.wrapping_add(1);
                if let Some(log) = log {
                    self.watch_recording(log);
                }
            }
            Ok(_) => {
                if was_recording {
                    self.sessions.stopped();
                }
            }
            Err(e)
                if e.get_ref()
                    .is_some_and(|source| source.is::<HandyResynced>()) =>
            {
                self.sessions.cancelled();
                self.sessions
                    .start_failed("O Handy foi ressincronizado. Repita o gesto");
            }
            Err(e) => {
                let what = if was_recording {
                    "parar o ditado; cancelando"
                } else {
                    "iniciar o ditado; cancelando"
                };
                report(events, "dictation", what, &e);
                self.cancel(events);
                if !was_recording {
                    self.sessions
                        .start_failed("Não foi possível iniciar o Handy");
                }
            }
        }
    }

    fn watch_recording(&self, log: HandyLog) {
        let jobs = self.jobs.clone();
        let generation = self.recording_generation;
        let deadline = Instant::now() + Duration::from_secs(2);
        if let Err(e) = std::thread::Builder::new()
            .name("toolbox-handy-ready".into())
            .spawn(move || {
                if matches!(log.wait_recording(deadline), Ok(true)) {
                    let _ = jobs.send(Job::DictationReady(generation));
                }
            })
        {
            tracing::warn!(source = "handy", kind = ?e.kind(), "observador do Handy indisponível");
        }
    }

    fn cancel(&mut self, events: &Sender<DaemonEvent>) {
        if let Err(e) = self.backend.cancel() {
            report(events, "dictation", "cancelar o ditado", &e);
        }
        self.sessions.cancelled();
    }

    fn run_action(&mut self, a: &Action, events: &Sender<DaemonEvent>) {
        if a.repeatable() {
            self.last = Some(a.clone());
        }
        tracing::info!(action = kind(a), "executando ação do menu");
        match a {
            // O mesmo caminho do gesto, para a fila de sessões ver o ditado do menu.
            Action::Dictation { mode } => {
                if self.backend.recording() || !self.refuse_start() {
                    self.toggle(*mode, events);
                }
            }
            Action::DictationCancel => self.cancel(events),
            // `last` só guarda repetíveis (e `Repeat` não é): a recursão para em um passo.
            Action::Repeat => match self.last.clone() {
                // O pedido digitado fica com as ferramentas de texto, só em memória.
                Some(Action::AskAi) => self.ask_ai(true, events),
                // O ditado e o cancelamento voltam ao laço, como uma escolha no menu: é ele que
                // acompanha a gravação (bandeja, `ctl`, clique lateral) e aborta a reescrita.
                Some(last @ (Action::Dictation { .. } | Action::DictationCancel)) => {
                    let _ = events.send(DaemonEvent::RunAction(last));
                }
                Some(last) => self.run_action(&last, events),
                None => {
                    tracing::info!("nada para repetir");
                    self.backend.notice(NOTHING_TO_REPEAT);
                }
            },
            Action::ImageTool { .. } | Action::PdfTool { .. } => {
                if let Err(e) = self.backend.file_tool(a, events) {
                    report(events, "file_tools", kind(a), &e);
                }
            }
            Action::Screenshot { .. }
            | Action::PickColor { .. }
            | Action::Ocr { .. }
            | Action::PinRegion
            | Action::AskScreen => {
                if let Err(e) = self.backend.capture_tool(a, events) {
                    report(events, "capture", kind(a), &e);
                }
            }
            Action::Snippets => {
                if let Err(e) = self.backend.snippets_open(&self.jobs, &self.snippets, None) {
                    report(events, "snippets", kind(a), &e);
                }
            }
            Action::Snippet { name } => self.snippet(name, events),
            Action::ClipboardHistory => {
                if let Err(e) = self.backend.clip_open(&self.jobs) {
                    report(events, "clip_window", kind(a), &e);
                }
            }
            Action::PasteNext => self
                .backend
                .paste_next(&mut |what, e| report(events, "clip_window", what, e)),
            // Fase 3, Task 1.
            Action::TextAi { op, instruction } => {
                if let Err(e) = self.backend.text_ai(*op, instruction.as_deref()) {
                    report(events, "text_ai", kind(a), &e);
                }
            }
            Action::AskAi => self.ask_ai(false, events),
            // Fase 3, Task 2.
            Action::Transform { op, length } => {
                if let Err(e) = self.backend.transform(*op, *length) {
                    report(events, "transform", kind(a), &e);
                }
            }
            Action::Studio { open, tool } => {
                if let Err(e) = self.backend.studio(open, tool.as_deref()) {
                    report(events, "studio", kind(a), &e);
                }
            }
            Action::PasteAs { format } => {
                if let Err(e) = self.backend.paste_as(*format) {
                    report(events, "paste_as", kind(a), &e);
                }
            }
            Action::Media { op } => match self.backend.media(*op) {
                Ok(Some(notice)) => self.backend.notice(notice),
                Ok(None) => {}
                Err(e) => report(events, "media", kind(a), &e),
            },
            _ => {
                if let Err(e) = self.backend.run(a) {
                    report(events, "actions", kind(a), &e);
                    if matches!(a, Action::Keys { .. }) && e.kind() == io::ErrorKind::TimedOut {
                        self.backend.notice(KEYS_WITHOUT_FOCUS);
                    }
                }
            }
        }
    }

    fn ask_ai(&mut self, repeat: bool, events: &Sender<DaemonEvent>) {
        if let Err(e) = self.backend.ask_ai(repeat) {
            report(events, "text_ai", "ask_ai", &e);
        }
    }

    /// Cola direto a frase `name`, ou abre a janela se ela pergunta algo.
    fn snippet(&mut self, name: &str, events: &Sender<DaemonEvent>) {
        let snippets = Arc::clone(&self.snippets);
        let Some(snippet) = snippets.iter().find(|s| s.name == name) else {
            return self.backend.notice(SNIPPET_MISSING);
        };
        let result = if toolbox_core::snippets::ask_labels(&snippet.text).is_empty() {
            self.backend.snippet_paste(&snippet.text, Vec::new())
        } else {
            self.backend
                .snippets_open(&self.jobs, &snippets, Some(name))
        };
        if let Err(e) = result {
            report(events, "snippets", "snippet", &e);
        }
    }

    /// Frase escolhida na janela (e respondida): vira a última ação e é colada.
    fn snippet_chosen(&mut self, name: &str, answers: Vec<String>, events: &Sender<DaemonEvent>) {
        let Some(snippet) = self.snippets.iter().find(|s| s.name == name) else {
            return self.backend.notice(SNIPPET_MISSING);
        };
        self.last = Some(Action::Snippet {
            name: name.to_owned(),
        });
        if let Err(e) = self.backend.snippet_paste(&snippet.text, answers) {
            report(events, "snippets", "snippet", &e);
        }
    }

    fn execute(&mut self, job: &Job, events: &Sender<DaemonEvent>) {
        match job {
            Job::StartDictation(mode) => {
                self.refused_gesture = !self.backend.recording() && self.refuse_start();
                if !self.refused_gesture {
                    self.toggle(*mode, events);
                }
                let _ = events.send(DaemonEvent::DictationStart {
                    recording: self.backend.recording(),
                });
            }
            Job::DictationReady(generation) => {
                if *generation == self.recording_generation && self.backend.recording() {
                    self.sessions.recording_confirmed();
                }
            }
            Job::StopDictation(mode) => {
                if std::mem::take(&mut self.refused_gesture) {
                    tracing::debug!("parada de um ditado recusado: nada a fazer");
                } else if !self.backend.recording() {
                    // Um toggle aqui começaria a gravar.
                    tracing::debug!("parada sem gravação em curso: nada a fazer");
                } else {
                    self.toggle(*mode, events);
                }
            }
            Job::CancelDictation => {
                self.refused_gesture = false;
                self.cancel(events);
            }
            Job::StartWindowDictation { target, on_started } => {
                if !self.sessions.window_target_active(*target) {
                    return;
                }
                if let Some(provider) = self.sessions.busy() {
                    on_started.0(Err(format!("Reescrita em andamento via {provider}")));
                    return;
                }
                if self.backend.recording() {
                    on_started.0(Err("Já há uma gravação em andamento".into()));
                    return;
                }
                self.backend.seq_end();
                self.sessions.prepare_window_marker();
                match self.backend.toggle(DictationMode::Plain) {
                    Ok(_) if self.backend.recording() => {
                        if !self.sessions.window_target_active(*target) {
                            // O cartão fechou durante o toggle: registra como descartado para
                            // suprimir eventual hook tardio e cancela no Handy na hora.
                            self.sessions.started_window(*target);
                            self.sessions.cancel_window(*target);
                            if let Err(e) = self.backend.cancel() {
                                report(events, "dictation", "cancelar o ditado da janela", &e);
                            }
                            return;
                        }
                        self.sessions.started_window(*target);
                        on_started.0(Ok(()));
                    }
                    Ok(_) => {
                        self.sessions.drop_window(*target);
                        on_started.0(Err(HANDY_UNAVAILABLE_MSG.into()));
                    }
                    Err(e)
                        if e.get_ref()
                            .is_some_and(|source| source.is::<HandyResynced>()) =>
                    {
                        self.sessions.drop_window(*target);
                        on_started.0(Err("O Handy foi ressincronizado. Repita o gesto".into()));
                    }
                    Err(e) => {
                        report(
                            events,
                            "dictation",
                            "iniciar o ditado na janela; cancelando",
                            &e,
                        );
                        if let Err(ce) = self.backend.cancel() {
                            report(events, "dictation", "cancelar o ditado da janela", &ce);
                        }
                        self.sessions.drop_window(*target);
                        on_started.0(Err(HANDY_UNAVAILABLE_MSG.into()));
                    }
                }
            }
            Job::StopWindowDictation(target) => {
                if !self.backend.recording()
                    || self.sessions.active_target() != Some(DictationTarget::Window(*target))
                {
                    return;
                }
                match self.backend.toggle(DictationMode::Plain) {
                    Ok(_) => self.sessions.stopped(),
                    Err(e) => {
                        report(
                            events,
                            "dictation",
                            "parar o ditado na janela; cancelando",
                            &e,
                        );
                        self.cancel(events);
                    }
                }
            }
            Job::CancelWindowDictation(target) => {
                // Cancela no Handy tanto durante a gravação quanto durante o processamento após
                // o segundo clique (`stopped`), preservando o descarte para um hook tardio.
                let needs_cancel = self.sessions.has_window_session(*target);
                self.sessions.cancel_window(*target);
                if needs_cancel && let Err(e) = self.backend.cancel() {
                    report(events, "dictation", "cancelar o ditado da janela", &e);
                }
            }
            Job::WindowDictationEndedByHandy(_target) => {
                if self.sessions.active_target().is_none() {
                    self.backend.mark_handy_idle();
                }
            }
            Job::Run(a) => self.run_action(a, events),
            Job::DictationOriginal(original) => self.backend.paste_dictation_original(original),
            Job::Remember(a) => {
                if a.repeatable() {
                    self.last = Some(a.clone());
                }
            }
            Job::Snippets(snippets) => self.snippets = Arc::clone(snippets),
            Job::ClipWindow(ClipWindowEvent::Snippet { name, answers, .. }) => {
                self.backend.clip_released();
                self.snippet_chosen(name, answers.0.clone(), events)
            }
            Job::ClipWindow(ev) => self.backend.clip_event(ev.clone(), &mut |what, e| {
                report(events, "clip_window", what, e)
            }),
            Job::ClipClear => self.backend.clip_clear(),
            Job::SeqPill { seq, outcome } => {
                self.backend.seq_pill(*seq, *outcome, &mut |what, e| {
                    report(events, "clip_window", what, e)
                })
            }
            Job::SeqClip { seq, event } => self.backend.seq_clip(*seq, *event, &mut |what, e| {
                report(events, "clip_window", what, e)
            }),
            Job::ClipTheme(general, others, history) => {
                self.backend
                    .set_clip_theme(general, others, history.as_deref())
            }
            Job::PillTheme(theme) => self.backend.set_pill_theme(theme.clone()),
            // Tratado no laço da thread.
            Job::Shutdown => {}
        }
    }
}

/// Dono da thread de trabalho.
#[derive(Debug)]
pub struct Worker {
    jobs: Option<Sender<Job>>,
    done: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(
        backend: impl Backend,
        sessions: impl Sessions,
        events: Sender<DaemonEvent>,
    ) -> io::Result<Self> {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (done_tx, done) = mpsc::channel();
        let own = jobs.clone();
        let thread = std::thread::Builder::new()
            .name("toolbox-worker".into())
            .spawn(move || {
                let mut exec = Exec {
                    backend,
                    sessions,
                    refused_gesture: false,
                    recording_generation: 0,
                    last: None,
                    snippets: Arc::from([]),
                    jobs: own,
                };
                // O prazo continua valendo quando outra pílula substitui a da sequência.
                loop {
                    exec.backend.expire_seq(Instant::now());
                    let job = match exec.backend.seq_deadline() {
                        Some(deadline) => match rx
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        {
                            Ok(job) => job,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => break,
                        },
                        None => match rx.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        },
                    };
                    if matches!(job, Job::Shutdown) {
                        break;
                    }
                    exec.execute(&job, &events);
                }
                // Antes do aviso de fim: a janela do clipboard fecha aqui (o `Drop` dela).
                drop(exec);
                let _ = done_tx.send(());
            })?;
        Ok(Worker {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
        })
    }

    pub fn sender(&self) -> Option<Sender<Job>> {
        self.jobs.clone()
    }

    pub fn send(&self, job: Job) {
        if self.jobs.as_ref().is_none_or(|j| j.send(job).is_err()) {
            tracing::error!("thread de trabalho indisponível");
        }
    }

    /// Fecha a fila e espera o que já estava nela terminar até `deadline`. Depois disso a thread
    /// é abandonada (o processo vai sair). Devolve `true` se terminou a tempo.
    pub fn finish(mut self, deadline: Instant) -> bool {
        // Depois de tudo o que já está na fila; a própria fila e o repasse da janela seguram
        // remetentes, então o fim precisa ser explícito.
        if let Some(jobs) = self.jobs.take() {
            let _ = jobs.send(Job::Shutdown);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let ok = self.done.recv_timeout(left).is_ok();
        if ok {
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        } else {
            tracing::error!("thread de trabalho não terminou no prazo; abandonada");
            self.thread.take();
        }
        ok
    }
}

impl Drop for Worker {
    /// Sem `finish` (saída por erro): a thread não fica presa esperando a própria fila.
    fn drop(&mut self) {
        if let Some(jobs) = self.jobs.take() {
            let _ = jobs.send(Job::Shutdown);
        }
    }
}

#[cfg(test)]
mod tests {
    #[derive(Default)]
    struct SentKeys(std::sync::Mutex<Vec<String>>);
    impl KeySink for SentKeys {
        fn send_combo(&self, combo: &str) -> io::Result<()> {
            self.0.lock().expect("lock").push(combo.into());
            Ok(())
        }
    }

    #[test]
    fn menu_keys_action_waits_for_focus_release() {
        let action = Action::Keys {
            combo: "ctrl+w".into(),
        };
        let mut handy = Handy::new("/não-executar".into());
        let sent = SentKeys::default();
        let gate = FocusGate::new();

        // Menu ainda com o teclado: o atalho só sai depois da soltura.
        gate.hold();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                assert!(sent.0.lock().expect("lock").is_empty());
                gate.release();
            });
            run_after_focus(&action, &sent, &mut handy, &gate, Duration::from_secs(5))
                .expect("enviado");
        });
        assert_eq!(*sent.0.lock().expect("lock"), ["ctrl+w"]);

        // O teclado não volta: nada é enviado.
        gate.hold();
        let error = run_after_focus(&action, &sent, &mut handy, &gate, Duration::from_millis(20))
            .expect_err("sem foco");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(sent.0.lock().expect("lock").len(), 1);
    }

    #[test]
    fn volume_keys_do_not_wait_for_the_open_menu() {
        use toolbox_core::action::MediaOp;
        let sent = SentKeys::default();
        let gate = FocusGate::new();
        gate.hold();
        let gated = FocusedKeys {
            keys: &sent,
            gate: &gate,
            timeout: Duration::from_millis(20),
        };
        let volume = media_keys(MediaOp::VolumeUp, &sent, &gated);
        assert!(volume.send_combo("volumeup").is_ok());
        let next = media_keys(MediaOp::Next, &sent, &gated);
        assert!(next.send_combo("nextsong").is_err());
        assert_eq!(*sent.0.lock().expect("lock"), ["volumeup"]);
    }

    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use toolbox_linux::clip_window::Answers;

    /// O backend real, sem nada conectado (sem Handy, clipboard, teclado nem janelas).
    fn real() -> Real<NoKeyboard> {
        let keys = Arc::new(Keys::None(NoKeyboard));
        Real {
            handy: Handy::new("handy-inexistente".into()),
            keys: NoKeyboard,
            clip: ClipUi::new(None, Default::default(), Arc::default()),
            clip_transient: None,
            text: TextTools::new(
                Default::default(),
                crate::dictation::RealProviders,
                None,
                keys,
                Arc::default(),
            ),
            file_notices: Default::default(),
            capture: Default::default(),
            activity: Default::default(),
            media: toolbox_linux::media::MediaController::new(),
            window_themes: Default::default(),
        }
    }

    fn named(name: &str) -> toolbox_core::theme::Theme {
        let mut t = toolbox_core::theme::Theme::toolbox();
        t.name = name.to_owned();
        t
    }

    /// Tema em que cada janela abre agora: histórico e frases, prévia do Texto com IA e
    /// "Pedir à IA", imagem fixada e "Perguntar sobre a tela".
    fn opening(r: &Real<NoKeyboard>) -> [String; 3] {
        [
            r.clip.opening_theme().name.clone(),
            r.text.theme().name,
            r.capture.opening_theme().name,
        ]
    }

    #[test]
    fn windows_open_in_the_theme_of_the_gesture_that_opens_them() {
        let mut r = real();
        r.set_clip_theme(
            &named("geral"),
            &Arc::from([named("pixel"), named("memphis")]),
            None,
        );
        assert_eq!(opening(&r), ["geral"; 3].map(String::from));
        // Escolhida numa gaveta (ou botão) com tema próprio: todas abrem no dela.
        r.set_pill_theme(Some("pixel".into()));
        assert_eq!(opening(&r), ["pixel"; 3].map(String::from));
        // A próxima abertura, por outro gesto, fica com o tema dele.
        r.set_pill_theme(Some("memphis".into()));
        assert_eq!(opening(&r), ["memphis"; 3].map(String::from));
        // Pela bandeja ou pelo ctl: o geral de novo.
        r.set_pill_theme(None);
        assert_eq!(opening(&r), ["geral"; 3].map(String::from));
        // Tema que não está em vigor: o geral.
        r.set_pill_theme(Some("sumiu".into()));
        assert_eq!(opening(&r), ["geral"; 3].map(String::from));
        // A recarga resolve de novo o tema de quem abre.
        r.set_pill_theme(Some("pixel".into()));
        r.set_clip_theme(&named("novo"), &Arc::from([named("pixel")]), None);
        assert_eq!(opening(&r), ["pixel"; 3].map(String::from));
        r.set_clip_theme(&named("novo"), &Arc::from([]), None);
        assert_eq!(opening(&r), ["novo"; 3].map(String::from));
    }

    /// A recarga do config retema cada janela aberta pelo tema de quem a abriu (resolvido nos
    /// temas novos), e não pelo da última ação; as próximas aberturas seguem quem abre agora.
    #[test]
    fn reload_rethemes_each_open_window_by_its_own_opener() {
        let mut r = real();
        let both = || Arc::from([named("pixel"), named("memphis")]);
        r.set_clip_theme(&named("geral"), &both(), None);
        // O histórico aberto pela gaveta "pixel"...
        r.set_pill_theme(Some("pixel".into()));
        r.clip.note_opened();
        assert_eq!(r.clip.window_theme().name, "pixel");
        // ...e depois uma ação da gaveta "memphis".
        r.set_pill_theme(Some("memphis".into()));
        let mut pixel = named("pixel");
        pixel.window.radius = 3.0;
        r.set_clip_theme(
            &named("novo"),
            &Arc::from([pixel.clone(), named("memphis")]),
            None,
        );
        // A janela aberta fica no "pixel" (o novo, recarregado); a próxima abre no "memphis".
        assert_eq!(*r.clip.window_theme(), pixel);
        assert_eq!(opening(&r), ["memphis"; 3].map(String::from));
        // Aberta pela bandeja: na recarga vai ao geral novo.
        r.set_pill_theme(None);
        r.clip.note_opened();
        r.set_pill_theme(Some("pixel".into()));
        r.set_clip_theme(&named("outro"), &both(), None);
        assert_eq!(r.clip.window_theme().name, "outro");
    }

    /// `clipboard.theme` vale no histórico e nas frases abertos sem tema próprio (bandeja,
    /// ctl, raiz do menu); a gaveta com tema vence. Prévia, Pedir à IA e capturas não o usam.
    #[test]
    fn history_preference_opens_the_history_unless_a_drawer_has_its_own() {
        let mut r = real();
        r.set_clip_theme(
            &named("geral"),
            &Arc::from([named("pixel")]),
            Some(&named("bege")),
        );
        assert_eq!(opening(&r), ["bege", "geral", "geral"].map(String::from));
        r.set_pill_theme(Some("geral".into()));
        assert_eq!(opening(&r), ["bege", "geral", "geral"].map(String::from));
        r.set_pill_theme(Some("pixel".into()));
        assert_eq!(opening(&r), ["pixel"; 3].map(String::from));
        // Aberto pela raiz e recarregado: continua na preferência.
        r.set_pill_theme(None);
        r.clip.note_opened();
        r.set_clip_theme(
            &named("geral"),
            &Arc::from([named("pixel")]),
            Some(&named("bege")),
        );
        assert_eq!(r.clip.window_theme().name, "bege");
    }

    /// O tema chega pela fila, antes do trabalho que abre a janela.
    #[test]
    fn pill_theme_job_reaches_the_windows_in_queue_order() {
        let mut r = real();
        r.set_clip_theme(&named("geral"), &Arc::from([named("pixel")]), None);
        let (events, _rx) = mpsc::channel();
        let (jobs, _jobs_rx) = mpsc::channel();
        let mut exec = Exec {
            backend: r,
            sessions: Fake::default(),
            refused_gesture: false,
            recording_generation: 0,
            last: None,
            snippets: Arc::from([]),
            jobs,
        };
        exec.execute(&Job::PillTheme(Some("pixel".into())), &events);
        assert_eq!(opening(&exec.backend), ["pixel"; 3].map(String::from));
        exec.execute(&Job::PillTheme(None), &events);
        assert_eq!(opening(&exec.backend), ["geral"; 3].map(String::from));
        exec.execute(
            &Job::ClipTheme(Box::new(named("novo")), Arc::from([named("pixel")]), None),
            &events,
        );
        assert_eq!(opening(&exec.backend), ["novo"; 3].map(String::from));
    }

    #[test]
    fn picked_color_goes_to_the_pill_with_its_swatch() {
        let activity = crate::activity::Activity::default();
        let (tx, rx) = mpsc::channel();
        let outcome = toolbox_linux::capture::CaptureOutcome {
            message: "#3DAEE9 copiado".into(),
            color: Some([0x3D, 0xAE, 0xE9]),
        };
        report_capture(Ok(outcome), true, &activity, &tx);
        assert_eq!(
            activity.colors(),
            [("#3DAEE9 copiado".to_owned(), [0x3D, 0xAE, 0xE9])]
        );
        assert!(activity.infos().is_empty());
        assert!(activity.notices().is_empty());
        assert!(rx.try_recv().is_err(), "sucesso não é erro de integração");
    }

    #[test]
    fn other_captures_and_cancellations_inform_without_swatch() {
        let activity = crate::activity::Activity::default();
        let (tx, rx) = mpsc::channel();
        let ocr = toolbox_linux::capture::CaptureOutcome {
            message: "Texto do recorte copiado".into(),
            color: None,
        };
        report_capture(Ok(ocr), false, &activity, &tx);
        let cancelled = Err(toolbox_linux::capture::CaptureError::Cancelled);
        report_capture(cancelled.clone(), true, &activity, &tx);
        report_capture(cancelled, false, &activity, &tx);
        assert_eq!(
            activity.infos(),
            [
                "Texto do recorte copiado",
                "Conta-gotas cancelado",
                "Captura cancelada"
            ]
        );
        assert!(activity.colors().is_empty());
        assert!(activity.notices().is_empty());
        assert!(rx.try_recv().is_err(), "cancelar não é erro de integração");
    }

    #[test]
    fn capture_failure_is_an_amber_notice_and_an_integration_error() {
        let activity = crate::activity::Activity::default();
        let (tx, rx) = mpsc::channel();
        report_capture(
            Err(toolbox_linux::capture::CaptureError::Clipboard),
            true,
            &activity,
            &tx,
        );
        assert_eq!(
            activity.notices(),
            ["Conta-gotas: não foi possível copiar o resultado"]
        );
        assert!(activity.infos().is_empty() && activity.colors().is_empty());
        assert!(matches!(
            rx.try_recv(),
            Ok(DaemonEvent::IntegrationError {
                source: "capture",
                ..
            })
        ));
    }

    #[derive(Debug, Default)]
    struct Log {
        seq_ends: usize,
        calls: Vec<String>,
        fail_toggle: bool,
        resync_toggle: bool,
        recording: bool,
        busy: Option<String>,
        media_notice: Option<&'static str>,
    }

    /// Backend e fila de sessões falsos, com um registro comum (a ordem importa).
    #[derive(Debug, Clone, Default)]
    struct Fake(Arc<Mutex<Log>>);

    impl Fake {
        fn calls(&self) -> Vec<String> {
            self.0.lock().unwrap().calls.clone()
        }
        fn push(&self, call: impl Into<String>) {
            self.0.lock().unwrap().calls.push(call.into());
        }
    }

    impl Backend for Fake {
        fn seq_end(&mut self) {
            self.0.lock().unwrap().seq_ends += 1;
        }
        fn snippets_open(
            &mut self,
            _jobs: &Sender<Job>,
            snippets: &[Snippet],
            ask: Option<&str>,
        ) -> io::Result<()> {
            self.push(format!("snippets_open {} {ask:?}", snippets.len()));
            Ok(())
        }
        fn snippet_paste(&mut self, text: &str, answers: Vec<String>) -> io::Result<()> {
            self.push(format!("snippet_paste {text} {}", answers.len()));
            Ok(())
        }
        fn ask_ai(&mut self, repeat: bool) -> io::Result<()> {
            self.push(format!("ask_ai {repeat}"));
            Ok(())
        }
        fn notice(&mut self, text: &str) {
            self.push(format!("notice {text}"));
        }
        fn toggle(&mut self, mode: DictationMode) -> io::Result<Option<HandyLog>> {
            let mut l = self.0.lock().unwrap();
            l.calls.push(format!("toggle {mode:?}"));
            std::thread::sleep(Duration::from_millis(50)); // como um CLI lento
            if l.resync_toggle {
                Err(io::Error::other(toolbox_linux::handy::HandyResynced))
            } else if l.fail_toggle {
                Err(io::Error::other("falhou"))
            } else {
                l.recording = !l.recording;
                Ok(None)
            }
        }
        fn cancel(&mut self) -> io::Result<()> {
            let mut l = self.0.lock().unwrap();
            l.recording = false;
            l.calls.push("cancel".into());
            Ok(())
        }
        fn recording(&self) -> bool {
            self.0.lock().unwrap().recording
        }
        fn capture_tool(
            &mut self,
            action: &Action,
            _events: &Sender<DaemonEvent>,
        ) -> io::Result<()> {
            self.push(format!("capture {}", kind(action)));
            Ok(())
        }
        fn run(&mut self, a: &Action) -> io::Result<()> {
            self.push(format!("run {}", kind(a)));
            if matches!(a, Action::Keys { combo } if combo == "sem+foco") {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(())
        }
        fn clip_open(&mut self, jobs: &Sender<Job>) -> io::Result<()> {
            self.push("clip_open");
            // Como a janela real: o evento volta pela própria fila.
            let _ = jobs.send(Job::ClipWindow(ClipWindowEvent::Closed));
            Err(io::Error::other("sem compositor"))
        }
        fn clip_event(
            &mut self,
            ev: ClipWindowEvent,
            report: &mut dyn FnMut(&'static str, &io::Error),
        ) {
            self.push(format!("clip_event {ev:?}"));
            report("colar", &io::Error::other("falhou"));
        }
        fn transform(
            &mut self,
            op: toolbox_core::transform::TransformOp,
            length: Option<u32>,
        ) -> io::Result<()> {
            self.push(format!("transform {} {length:?}", op.as_str()));
            Ok(())
        }

        fn studio(
            &mut self,
            open: &toolbox_core::action::StudioOpen,
            tool: Option<&str>,
        ) -> io::Result<()> {
            self.push(format!("studio {} {tool:?}", open.to_arg()));
            Ok(())
        }
        fn paste_as(&mut self, format: toolbox_core::action::PasteFormat) -> io::Result<()> {
            self.push(format!("paste_as {}", format.id()));
            Ok(())
        }
        fn media(&mut self, op: toolbox_core::action::MediaOp) -> io::Result<Option<&'static str>> {
            let notice = {
                let mut l = self.0.lock().unwrap();
                l.calls.push(format!("media {}", op.id()));
                l.media_notice
            };
            Ok(notice)
        }
    }

    impl Sessions for Fake {
        fn busy(&self) -> Option<String> {
            self.0.lock().unwrap().busy.clone()
        }
        fn refused(&self, provider: &str) {
            self.push(format!("refused {provider}"));
        }
        fn started(&self, mode: DictationMode) {
            self.push(format!("started {}", mode.id()));
        }
        fn stopped(&self) {
            self.push("stopped");
        }
        fn cancelled(&self) {
            self.push("cancelled");
        }
    }

    fn spawn(fake: &Fake) -> (Worker, Receiver<DaemonEvent>) {
        let (tx, rx) = mpsc::channel();
        (Worker::spawn(fake.clone(), fake.clone(), tx).unwrap(), rx)
    }

    fn finish(w: Worker) {
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
    }

    /// Sem provedor de reescrita: só a fila de sessões e a pílula do `Dictation` real importam.
    struct NoProviders;

    impl crate::dictation::ProviderFactory for NoProviders {
        fn build(
            &self,
            _: &str,
            _: &toolbox_core::dictation::ProviderConfig,
        ) -> Result<Box<dyn toolbox_core::rewrite::RewriteProvider>, String> {
            Err("sem provedor".into())
        }
    }

    #[test]
    fn gesture_shows_the_recording_pill_until_stop_and_failure_clears_it() {
        use crate::activity::{Activity, RECORDING};
        let fake = Fake::default();
        let dictation = Arc::new(crate::dictation::Dictation::new(
            toolbox_core::dictation::DictationConfig::default(),
            NoProviders,
        ));
        let activity = Activity::default();
        dictation.set_activity(activity.clone());
        let (jobs, _jobs_rx) = mpsc::channel();
        let mut exec = Exec {
            backend: fake.clone(),
            sessions: Arc::clone(&dictation),
            refused_gesture: false,
            recording_generation: 0,
            last: None,
            snippets: Arc::from([]),
            jobs,
        };
        let (events, _rx) = mpsc::channel();
        let corrigido = DictationMode::parse("corrigido").unwrap();
        // Grava mesmo sem confirmação. Só o marcador da própria sessão mostra "Pode falar".
        exec.execute(&Job::StartDictation(corrigido), &events);
        assert_eq!(activity.current(), Some("Gravando…"));
        exec.execute(&Job::DictationReady(1), &events);
        assert_eq!(activity.current(), Some(RECORDING));
        exec.execute(&Job::StopDictation(corrigido), &events);
        assert_eq!(activity.current(), None);
        exec.execute(&Job::StartDictation(corrigido), &events);
        exec.execute(&Job::DictationReady(1), &events);
        assert_eq!(activity.current(), Some("Gravando…"));
        exec.execute(&Job::StopDictation(corrigido), &events);
        assert_eq!(activity.current(), None);
        // Início que falha: nada de pílula (o toggle nem começou a gravar).
        fake.0.lock().unwrap().fail_toggle = true;
        exec.execute(&Job::StartDictation(corrigido), &events);
        assert_eq!(activity.current(), None);
        // Parada que falha: o worker cancela no Handy e a pílula cai.
        fake.0.lock().unwrap().fail_toggle = false;
        exec.execute(&Job::StartDictation(corrigido), &events);
        assert_eq!(activity.current(), Some("Gravando…"));
        fake.0.lock().unwrap().fail_toggle = true;
        exec.execute(&Job::StopDictation(corrigido), &events);
        assert_eq!(activity.current(), None);
        assert!(!fake.recording());
        // Cancelamento do usuário durante a gravação.
        fake.0.lock().unwrap().fail_toggle = false;
        exec.execute(&Job::StartDictation(corrigido), &events);
        assert_eq!(activity.current(), Some("Gravando…"));
        exec.execute(&Job::CancelDictation, &events);
        assert_eq!(activity.current(), None);
        // Ditado do menu: o mesmo caminho (toggle de início e de parada).
        let menu = Job::Run(Action::Dictation { mode: corrigido });
        exec.execute(&menu, &events);
        assert_eq!(activity.current(), Some("Gravando…"));
        exec.execute(&menu, &events);
        assert_eq!(activity.current(), None);
    }

    #[test]
    fn jobs_run_in_order_off_the_caller_thread() {
        let fake = Fake::default();
        let (w, rx) = spawn(&fake);
        let t = Instant::now();
        w.send(Job::StartDictation(DictationMode::PostProcess));
        w.send(Job::Run(Action::Keys {
            combo: "ctrl+v".into(),
        }));
        w.send(Job::StopDictation(DictationMode::PostProcess));
        assert!(
            t.elapsed() < Duration::from_millis(20),
            "send não espera o toggle"
        );
        finish(w);
        assert_eq!(
            fake.calls(),
            vec![
                "toggle PostProcess",
                "started post_process",
                "run keys",
                "toggle PostProcess",
                "stopped"
            ]
        );
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![DaemonEvent::DictationStart { recording: true }],
            "sem erros; o início devolve o resultado"
        );
    }

    #[test]
    fn failed_stop_cancels_and_reports_without_content() {
        let fake = Fake::default();
        fake.0.lock().unwrap().fail_toggle = true;
        fake.0.lock().unwrap().recording = true;
        let (w, rx) = spawn(&fake);
        w.send(Job::StopDictation(DictationMode::Plain));
        finish(w);
        assert_eq!(fake.calls(), vec!["toggle Plain", "cancel", "cancelled"]);
        assert!(matches!(
            rx.try_recv(),
            Ok(DaemonEvent::IntegrationError {
                source: "dictation",
                ..
            })
        ));
    }

    #[test]
    fn revisao_ressincronizacao_avisa_para_repetir_sem_cancelar_de_novo() {
        let fake = Fake::default();
        fake.0.lock().unwrap().resync_toggle = true;
        let sessions = Arc::new(crate::dictation::Dictation::new(
            Default::default(),
            NoProviders,
        ));
        let activity = crate::activity::Activity::default();
        sessions.set_activity(activity.clone());
        let (events, rx) = mpsc::channel();
        let worker = Worker::spawn(fake.clone(), sessions, events).unwrap();
        worker.send(Job::StartDictation(DictationMode::Plain));
        finish(worker);
        assert_eq!(
            activity.notices(),
            ["O Handy foi ressincronizado. Repita o gesto"]
        );
        assert_eq!(fake.calls(), ["toggle Plain"]);
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::DictationStart { recording: false }
        );
    }

    #[test]
    fn session_enters_the_queue_only_after_a_successful_start() {
        let fake = Fake::default();
        fake.0.lock().unwrap().fail_toggle = true;
        let (w, rx) = spawn(&fake);
        w.send(Job::StartDictation(
            DictationMode::parse("corrigido").unwrap(),
        ));
        finish(w);
        assert_eq!(
            fake.calls(),
            vec!["toggle Mode(ModeId(\"natural\"))", "cancel", "cancelled"],
            "início que falha cancela (estado do Handy incerto) e esvazia a fila"
        );
        let events: Vec<_> = rx.try_iter().collect();
        assert!(matches!(
            events[..],
            [
                DaemonEvent::IntegrationError {
                    source: "dictation",
                    ..
                },
                DaemonEvent::DictationStart { recording: false }
            ]
        ));
    }

    #[test]
    fn stop_without_recording_never_opens_the_mic() {
        // `ctl dictate-toggle` depois que o menu já parou: o toggle começaria a gravar.
        let fake = Fake::default();
        let (w, rx) = spawn(&fake);
        w.send(Job::StopDictation(DictationMode::Plain));
        finish(w);
        assert!(fake.calls().is_empty());
        assert!(!fake.recording());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn refused_start_is_reported_back_to_the_loop() {
        let fake = Fake::default();
        fake.0.lock().unwrap().busy = Some("local".into());
        let (w, rx) = spawn(&fake);
        w.send(Job::StartDictation(DictationMode::Plain));
        finish(w);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![DaemonEvent::DictationStart { recording: false }]
        );
    }

    #[test]
    fn dictation_is_refused_while_rewriting_and_its_stop_is_ignored() {
        let fake = Fake::default();
        fake.0.lock().unwrap().busy = Some("local".into());
        let (w, _rx) = spawn(&fake);
        let topicos = DictationMode::parse("topicos").unwrap();
        w.send(Job::StartDictation(topicos));
        w.send(Job::StopDictation(topicos));
        // Menu também recusa.
        w.send(Job::Run(Action::Dictation { mode: topicos }));
        finish(w);
        assert_eq!(fake.calls(), vec!["refused local", "refused local"]);
        assert!(!fake.recording(), "nunca começou a gravar");

        // Acabou a reescrita: o próximo gesto funciona.
        fake.0.lock().unwrap().busy = None;
        let (w, _rx) = spawn(&fake);
        w.send(Job::StartDictation(topicos));
        w.send(Job::StopDictation(topicos));
        finish(w);
        assert_eq!(
            fake.calls()[2..],
            [
                "toggle Mode(ModeId(\"topicos\"))",
                "started topicos",
                "toggle Mode(ModeId(\"topicos\"))",
                "stopped"
            ]
        );
    }

    #[test]
    fn busy_never_blocks_stopping_a_recording() {
        let fake = Fake::default();
        fake.0.lock().unwrap().recording = true; // o menu começou antes da reescrita
        fake.0.lock().unwrap().busy = Some("local".into());
        let (w, _rx) = spawn(&fake);
        w.send(Job::Run(Action::Dictation {
            mode: DictationMode::Plain,
        }));
        finish(w);
        assert_eq!(fake.calls(), vec!["toggle Plain", "stopped"]);
    }

    #[test]
    fn menu_dictation_and_cancel_feed_the_queue() {
        let fake = Fake::default();
        let (w, _rx) = spawn(&fake);
        let corrigido = DictationMode::parse("corrigido").unwrap();
        w.send(Job::Run(Action::Dictation { mode: corrigido }));
        w.send(Job::Run(Action::DictationCancel));
        w.send(Job::Run(Action::Dictation { mode: corrigido }));
        w.send(Job::Run(Action::Dictation { mode: corrigido }));
        finish(w);
        let toggle = "toggle Mode(ModeId(\"natural\"))";
        assert_eq!(
            fake.calls(),
            vec![
                toggle,
                "started natural",
                "cancel",
                "cancelled",
                toggle,
                "started natural",
                toggle,
                "stopped"
            ]
        );
    }

    #[test]
    fn o_ditado_encerra_a_sequencia_antes_de_o_handy_mexer_no_clipboard() {
        let fake = Fake::default();
        let (w, _rx) = spawn(&fake);
        w.send(Job::StartDictation(DictationMode::Plain));
        finish(w);
        assert_eq!(fake.0.lock().unwrap().seq_ends, 1);
    }

    #[test]
    fn finish_gives_up_at_the_deadline() {
        let fake = Fake::default();
        let (w, _rx) = spawn(&fake);
        for _ in 0..10 {
            w.send(Job::StartDictation(DictationMode::Plain)); // 10 × 50 ms
        }
        let t = Instant::now();
        assert!(!w.finish(Instant::now() + Duration::from_millis(100)));
        assert!(t.elapsed() < Duration::from_millis(300));
    }

    #[test]
    fn clipboard_history_opens_the_window_and_its_events_come_back_through_the_queue() {
        let fake = Fake::default();
        let (w, rx) = spawn(&fake);
        w.send(Job::Run(Action::ClipboardHistory));
        // O evento devolvido pela janela pode chegar depois do `Shutdown`: espera a volta.
        let t = Instant::now();
        while fake.calls().len() < 2 && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        finish(w);
        assert_eq!(fake.calls(), vec!["clip_open", "clip_event Closed"]);
        let sources: Vec<_> = rx
            .try_iter()
            .map(|e| match e {
                DaemonEvent::IntegrationError { source, .. } => source,
                _ => "outro",
            })
            .collect();
        assert_eq!(sources, vec!["clip_window", "clip_window"]);
    }

    #[test]
    fn finish_ends_the_queue_even_with_extra_senders_alive() {
        let fake = Fake::default();
        let (w, _rx) = spawn(&fake);
        // A janela guarda um remetente da fila: só o `Shutdown` encerra.
        w.send(Job::Run(Action::ClipboardHistory));
        finish(w);
        assert_eq!(fake.calls()[0], "clip_open");
    }

    #[test]
    fn transform_goes_to_the_backend_off_the_caller_thread() {
        let fake = Fake::default();
        let (w, rx) = spawn(&fake);
        w.send(Job::Run(Action::Transform {
            op: toolbox_core::transform::TransformOp::Password,
            length: Some(32),
        }));
        finish(w);
        assert_eq!(fake.calls(), ["transform password Some(32)"]);
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn studio_goes_to_the_backend() {
        let fake = Fake::default();
        let (w, _rx) = spawn(&fake);
        w.send(Job::Run(Action::Studio {
            open: toolbox_core::action::StudioOpen::Set {
                name: "Meu conjunto".into(),
            },
            tool: Some("text.clean".into()),
        }));
        finish(w);
        assert_eq!(
            fake.calls(),
            ["studio set:Meu conjunto Some(\"text.clean\")"]
        );
    }

    // Leva 1, Task 3 — Repetir.
    fn upper() -> Action {
        Action::Transform {
            op: toolbox_core::transform::TransformOp::Upper,
            length: None,
        }
    }

    fn run_all(fake: &Fake, actions: &[Action]) {
        let (w, _rx) = spawn(fake);
        for a in actions {
            w.send(Job::Run(a.clone()));
        }
        finish(w);
    }

    fn upper_call() -> String {
        format!(
            "transform {} None",
            toolbox_core::transform::TransformOp::Upper.as_str()
        )
    }

    fn launch() -> Action {
        Action::Launch {
            command: vec!["kate".into()],
        }
    }

    #[test]
    fn repeat_records_button_action() {
        use crate::logic::{Effect, State};
        use toolbox_core::{ButtonRole, Config, SideButton};
        let mut config = Config::default();
        config.buttons.forward = ButtonRole::Action { action: upper() };
        let mut state = State::new(config).0;
        let mut actions: Vec<Action> = state
            .handle(DaemonEvent::LongStart(SideButton::Forward))
            .into_iter()
            .filter_map(|e| match e {
                Effect::RunAction(a) => Some(a),
                _ => None,
            })
            .collect();
        actions.push(Action::Repeat);
        let fake = Fake::default();
        run_all(&fake, &actions);
        assert_eq!(fake.calls(), [upper_call(), upper_call()]);
    }

    #[test]
    fn repeat_reopens_studio_with_same_args() {
        let fake = Fake::default();
        let studio = Action::Studio {
            open: toolbox_core::action::StudioOpen::Recipe {
                name: "Minha receita".into(),
            },
            tool: Some("text.clean".into()),
        };
        run_all(&fake, &[upper(), studio, Action::Repeat]);
        let call = "studio recipe:Minha receita Some(\"text.clean\")";
        assert_eq!(fake.calls(), [upper_call(), call.into(), call.into()]);
    }

    #[test]
    fn repeat_relaunches_app() {
        let fake = Fake::default();
        run_all(&fake, &[launch(), Action::Repeat]);
        assert_eq!(fake.calls(), ["run launch", "run launch"]);
    }

    #[test]
    fn keys_without_focus_show_a_notice() {
        let fake = Fake::default();
        let keys = Action::Keys {
            combo: "sem+foco".into(),
        };
        run_all(&fake, &[keys]);
        assert_eq!(
            fake.calls(),
            [
                "run keys".to_owned(),
                format!("notice {KEYS_WITHOUT_FOCUS}")
            ]
        );
    }

    #[test]
    fn repeat_without_history_shows_visible_notice() {
        let fake = Fake::default();
        run_all(&fake, &[Action::Repeat]);
        let text = "Nada para repetir ainda — use uma ação do menu primeiro";
        assert_eq!(fake.calls(), [format!("notice {text}")]);
        // A frase cabe inteira na pílula: mais estreita que um texto que estoura o limite.
        let cut = toolbox_radial::pill_notice_size(&"m".repeat(200)).0;
        assert!(toolbox_radial::pill_notice_size(text).0 < cut);
    }

    #[test]
    fn every_action_except_repeat_is_recorded() {
        // O histórico do clipboard é refeito pela própria thread.
        let fake = Fake::default();
        run_all(&fake, &[launch(), Action::ClipboardHistory, Action::Repeat]);
        let calls = fake.calls();
        let count = |what: &str| calls.iter().filter(|c| *c == what).count();
        assert_eq!(count("run launch"), 1, "{calls:?}");
        assert_eq!(count("clip_open"), 2, "{calls:?}");
        // O cancelamento volta ao laço, que também esquece a gravação e aborta a reescrita.
        let fake = Fake::default();
        let (w, rx) = spawn(&fake);
        for a in [launch(), Action::DictationCancel, Action::Repeat] {
            w.send(Job::Run(a));
        }
        finish(w);
        assert_eq!(fake.calls(), ["run launch", "cancel", "cancelled"]);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [DaemonEvent::RunAction(Action::DictationCancel)]
        );
    }

    #[test]
    fn repeat_never_records_itself() {
        let fake = Fake::default();
        run_all(&fake, &[launch(), Action::Repeat, Action::Repeat]);
        assert_eq!(fake.calls(), ["run launch"; 3]);
    }

    #[test]
    fn repeat_of_dictation_goes_back_through_the_loop_with_the_same_mode() {
        // O toggle direto na thread deixaria o laço sem saber que há uma gravação.
        let fake = Fake::default();
        let mode = DictationMode::parse("corrigido").unwrap();
        let (w, rx) = spawn(&fake);
        w.send(Job::Remember(Action::Dictation { mode }));
        w.send(Job::Run(Action::Repeat));
        finish(w);
        assert!(fake.calls().is_empty(), "{:?}", fake.calls());
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [DaemonEvent::RunAction(Action::Dictation { mode })]
        );
    }

    #[test]
    fn repeat_reruns_last_repeatable() {
        let fake = Fake::default();
        run_all(&fake, &[upper(), Action::Repeat]);
        assert_eq!(fake.calls(), [upper_call(), upper_call()]);
    }

    #[test]
    fn last_action_not_persisted_to_disk() {
        // Só memória: uma thread nova (o daemon reiniciado) não lembra de nada.
        let fake = Fake::default();
        run_all(&fake, &[upper()]);
        run_all(&fake, &[Action::Repeat]);
        assert_eq!(
            fake.calls(),
            [upper_call(), format!("notice {NOTHING_TO_REPEAT}")]
        );
    }

    // Leva 1, Task 4 — frases.
    fn phrases() -> Job {
        Job::Snippets(
            vec![
                Snippet {
                    name: "Oi".into(),
                    text: "olá".into(),
                },
                Snippet {
                    name: "Nome".into(),
                    text: "{perguntar:Nome}".into(),
                },
            ]
            .into(),
        )
    }

    fn snippet(name: &str) -> Job {
        Job::Run(Action::Snippet { name: name.into() })
    }

    fn run_jobs(fake: &Fake, jobs: Vec<Job>) {
        let (w, _rx) = spawn(fake);
        for job in jobs {
            w.send(job);
        }
        finish(w);
    }

    #[test]
    fn snippet_pastes_directly_or_opens_the_window_to_ask() {
        let fake = Fake::default();
        run_jobs(
            &fake,
            vec![
                phrases(),
                Job::Run(Action::Snippets),
                snippet("Oi"),
                snippet("Nome"),
                snippet("Sumiu"),
            ],
        );
        assert_eq!(
            fake.calls(),
            [
                "snippets_open 2 None".to_owned(),
                "snippet_paste olá 0".to_owned(),
                "snippets_open 2 Some(\"Nome\")".to_owned(),
                format!("notice {SNIPPET_MISSING}"),
            ]
        );
    }

    #[test]
    fn chosen_snippet_is_pasted_and_repeatable_and_closing_pastes_nothing() {
        let fake = Fake::default();
        run_jobs(
            &fake,
            vec![
                phrases(),
                Job::ClipWindow(ClipWindowEvent::Closed),
                Job::Run(Action::Repeat),
                Job::ClipWindow(ClipWindowEvent::Snippet {
                    name: "Oi".into(),
                    answers: Answers(Vec::new()),
                    focus_returned: true,
                }),
                Job::Run(Action::Repeat),
            ],
        );
        let calls = fake.calls();
        assert!(calls[0].starts_with("clip_event Closed"), "{calls:?}");
        let pastes: Vec<_> = calls
            .iter()
            .filter(|c| c.starts_with("snippet_paste"))
            .collect();
        assert_eq!(pastes.len(), 2, "{calls:?}");
        assert!(calls.contains(&format!("notice {NOTHING_TO_REPEAT}")));
    }

    #[test]
    fn missing_keyboard_is_a_clear_error() {
        let e = NoKeyboard.send_combo("ctrl+v").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotConnected);
    }

    #[test]
    fn ask_ai_repeat_reuses_the_prompt() {
        let fake = Fake::default();
        run_all(&fake, &[Action::AskAi, Action::Repeat]);
        assert_eq!(fake.calls(), ["ask_ai false", "ask_ai true"]);
    }

    #[test]
    fn actions_are_repeatable() {
        use toolbox_core::action::{MediaOp, PasteFormat};
        let paste = Action::PasteAs {
            format: PasteFormat::CleanUrl,
        };
        let media = Action::Media { op: MediaOp::Next };
        assert!(paste.repeatable());
        assert!(media.repeatable());

        let fake = Fake::default();
        run_all(&fake, &[paste, Action::Repeat, media, Action::Repeat]);
        assert_eq!(
            fake.calls(),
            [
                "paste_as clean_url",
                "paste_as clean_url",
                "media next",
                "media next",
            ]
        );
    }

    #[test]
    fn media_without_player_notices_in_worker() {
        use toolbox_core::action::MediaOp;
        let fake = Fake::default();
        fake.0.lock().unwrap().media_notice = Some(toolbox_linux::media::NO_PLAYER_NOTICE);
        let (w, rx) = spawn(&fake);
        w.send(Job::Run(Action::Media {
            op: MediaOp::PlayPause,
        }));
        finish(w);
        assert_eq!(
            fake.calls(),
            [
                "media play_pause".to_owned(),
                format!("notice {}", toolbox_linux::media::NO_PLAYER_NOTICE),
            ]
        );
        // Sem player é aviso, não erro de integração.
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn key_and_volume_actions_are_remembered_for_repeat() {
        use toolbox_core::action::MediaOp;
        let fake = Fake::default();
        run_all(
            &fake,
            &[
                Action::Keys {
                    combo: "ctrl+v".into(),
                },
                Action::Repeat,
                Action::Media {
                    op: MediaOp::VolumeUp,
                },
                Action::Repeat,
            ],
        );
        assert_eq!(
            fake.calls(),
            ["run keys", "run keys", "media volume_up", "media volume_up"]
        );
    }

    #[test]
    fn media_no_effect_shows_pill_notice_without_integration_error() {
        use toolbox_core::action::MediaOp;
        let fake = Fake::default();
        fake.0.lock().unwrap().media_notice =
            Some(toolbox_linux::media::BROWSER_INTEGRATION_NOTICE);
        let (w, rx) = spawn(&fake);
        w.send(Job::Run(Action::Media { op: MediaOp::Next }));
        finish(w);
        assert_eq!(
            fake.calls(),
            [
                "media next".to_owned(),
                format!(
                    "notice {}",
                    toolbox_linux::media::BROWSER_INTEGRATION_NOTICE
                ),
            ]
        );
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn ask_screen_dispatches_to_capture_tool() {
        let fake = Fake::default();
        run_all(&fake, &[Action::AskScreen]);
        assert_eq!(fake.calls(), ["capture ask_screen"]);
    }

    #[test]
    fn pin_region_dispatches_to_capture_tool_and_repeats() {
        let fake = Fake::default();
        run_all(&fake, &[Action::PinRegion, Action::Repeat]);
        assert_eq!(fake.calls(), ["capture pin_region", "capture pin_region"]);
    }
}
