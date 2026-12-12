//! Overlay nativo, com foco de teclado só enquanto o menu está aberto e sem trabalho periódico
//! quando fechado.
// Scaffolding adaptado do Smithay client-toolkit 0.19.2, examples/simple_layer.rs.
// https://github.com/Smithay/client-toolkit/blob/v0.19.2/examples/simple_layer.rs
// Licença MIT, versão fixada v0.19.2; adaptação do spike 08 do ToolBox.
/*
Copyright (c) 2018 Victor Berger

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
*/
#[cfg(not(feature = "overlay-example"))]
use crate::{focus::MENU_KEYBOARD, mic_level};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RepeatInfo},
        pointer::{
            PointerEvent, PointerEventKind, PointerHandler, cursor_shape::CursorShapeManager,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
#[cfg(feature = "overlay-example")]
use toolbox_linux::{focus::MENU_KEYBOARD, mic_level};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_callback, wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

use std::borrow::Cow;
use std::{
    collections::{HashMap, HashSet},
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::net::UnixStream,
    },
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use toolbox_core::menu::Highlight;
use toolbox_core::theme::{BackdropMode, MotionSettings, Theme};
use toolbox_core::{Action, AimSource, DaemonEvent, MediaOp, Menu, MenuItem, MenuOutcome};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};

/// Um tema como o overlay o recebe: o tema, o movimento dele (tempo, amplitude e loop) e o
/// modo do fundo em vigor ([`toolbox_core::Config::backdrop_mode`]: o do tema vence o
/// `menu_backdrop` geral). O modo vem ao lado, e não gravado no tema: mudar só o fundo não
/// muda o tema, e a pílula de um trabalho em andamento, que não usa o fundo, fica como está.
pub type OverlayTheme = (Theme, MotionSettings, BackdropMode);
#[cfg(test)]
use toolbox_radial::OPEN_ANIMATION_MS;
use toolbox_radial::{
    FusionBlur, FusionLevel, FusionScratch, Hit, ItemLook, MenuFrame, RadialIcon, Skin,
    compose_fusion, description_offset, hit, layout,
};
// Ícones do tema: na biblioteca, `crate::icons` (lib.rs). Com a feature `overlay-example` este
// arquivo é também a raiz do exemplo e declara o módulo; a lib o reexporta.
#[cfg(not(feature = "overlay-example"))]
use crate::icons;
#[cfg(feature = "overlay-example")]
#[path = "icons.rs"]
pub mod icons;
#[path = "window_thumbs.rs"]
mod window_thumbs;
use toolbox_radial::{
    ThumbnailCard,
    thumbnail_layout::{THUMBNAILS_PER_PAGE, ThumbnailLayout, ThumbnailLayoutCache},
};
use wayland_client::Dispatch;
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1 as fmanager, wp_fractional_scale_v1 as fscale,
    },
    presentation_time::client::{wp_presentation, wp_presentation_feedback as feedback},
    viewporter::client::{wp_viewport, wp_viewporter},
};
use wayland_protocols_plasma::screencast::v1::client::{
    zkde_screencast_stream_unstable_v1 as capture_stream,
    zkde_screencast_unstable_v1::ZkdeScreencastUnstableV1,
};
use window_thumbs::WindowThumbs;

/// Origem da abertura, conforme contrato do núcleo/daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    HeldButton,
    Click,
    /// Seletor de janelas segurado (Leva 3b, Task 12): empurrar além do anel numa gaveta abre
    /// a segunda roda mantendo o botão segurado.
    HeldPushOut,
    /// Seletor P2: cartões na tela do cursor, páginas pela roda.
    HeldThumbnails,
}
#[derive(Debug)]
struct OpenRequest {
    requested: Instant,
    mru_release_target: Option<Vec<usize>>,
    /// Menu aberto pelo controle (gamepad): guiado por [`Command::PadAim`] e companhia, sem
    /// teclado.
    pad: bool,
    /// Abre no centro da tela, sem esperar o ponteiro (seletor de janelas do controle).
    screen_center: bool,
}

#[derive(Debug)]
enum Command {
    /// Abre `Menu`; o nome é o tema do botão que o abriu (`None`: o geral) e o número, a
    /// geração que volta no desfecho ([`DaemonEvent::Menu`]).
    Open(Menu, OpenMode, Option<String>, u64, OpenRequest),
    Release,
    Close,
    /// Lista nova do seletor aberto: (menu, geração atual, geração nova).
    UpdateSwitcher(Menu, u64, u64),
    /// Direção do controle (`x` à direita, `y` para baixo; `(0, 0)` = centro, módulo até 1).
    PadAim(f32, f32, AimSource),
    /// Analógico direito sozinho (zona morta própria); `(0, 0)` rearma.
    PadRight(f32, f32),
    /// O gatilho do controle foi solto (o booleano é `stay_open`).
    PadRelease(bool),
    /// `A`: confirma o item apontado.
    PadConfirm,
    /// `B`: volta uma gaveta ou cancela.
    PadCancel,
    /// Botão de atalho (código evdev): escolhe o item da gaveta atual com esse `pad_button`.
    PadShortcut(u16),
    /// A janela ativa está (ou não) em tela cheia: vale a partir da próxima entrada do ponteiro.
    SetFullscreen(bool),
    /// Começa um trabalho com a pílula `label`; `near` = perto da última escolha no menu.
    PillBegin {
        id: u64,
        label: &'static str,
        near: bool,
        since: Instant,
        /// Gravação (o ditado ouvindo): ponto vermelho pulsando no lugar do arco.
        recording: bool,
        level: Option<mic_level::Level>,
        /// Tema da pílula (`None`: o geral), o do gesto que criou o trabalho.
        theme: Option<String>,
    },
    /// Aviso `text` (frase fixa, números ou o resultado pedido, como o código da cor do
    /// conta-gotas; nunca conteúdo lido do usuário) no lugar do arco; `near` como em
    /// `PillBegin`. De falha (âmbar, [`PILL_NOTICE`]) ou informativo (`info`, [`PILL_INFO`]).
    PillNotice {
        id: u64,
        text: String,
        near: bool,
        since: Instant,
        info: bool,
        /// Amostra de cor (o conta-gotas) no lugar do "i" do aviso informativo.
        swatch: Option<[u8; 3]>,
        /// Tema da pílula, como em `PillBegin`.
        theme: Option<String>,
    },
    /// Pílula clicável ([`PillHandle::offer`]).
    PillOffer {
        id: u64,
        label: String,
        offer: Offer,
        since: Instant,
        theme: Option<String>,
    },
    /// Fim do trabalho `id` (qualquer desfecho).
    PillEnd(u64),
    /// O medidor do microfone falhou: só registra; a pílula segue com a animação.
    MicUnavailable,
    /// Temas do menu e das pílulas, cada um com a intensidade do movimento, e o loop (no
    /// início e a cada recarga da configuração). O primeiro é o geral.
    SetThemes(Vec<OverlayTheme>),
    /// Liga ou desliga a descrição ao lado do item em foco (`show_descriptions`).
    SetDescriptions(bool),
    /// Botão do controle que fecha a janela em foco no seletor (`None`: nenhum).
    SetPadCloseButton(Option<u16>),
    PillClear,
    Shutdown,
}
/// Dono da thread e do fd de controle; Drop fecha a surface e encerra a thread.
#[derive(Debug)]
pub struct OverlayHandle {
    commands: Sender<Command>,
    wake: UnixStream,
    worker: Option<JoinHandle<()>>,
    events: Sender<DaemonEvent>,
    /// Baixa antes do `IntegrationError` do fim do laço: quem recebe o erro sabe, por
    /// [`OverlayHandle::is_running`], se foi a thread que acabou ou só uma falha passageira.
    running: Arc<AtomicBool>,
}
impl OverlayHandle {
    pub fn spawn(tx: Sender<DaemonEvent>) -> io::Result<Self> {
        let (wake, read) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        read.set_nonblocking(true)?;
        // A thread de ícones acorda o laço pelo mesmo fd de controle.
        let icon_wake = wake.try_clone()?;
        let (commands, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let events = tx.clone();
        let running = Arc::new(AtomicBool::new(true));
        let alive = running.clone();
        let worker = thread::Builder::new()
            .name("toolbox-overlay".into())
            .spawn(move || match Runtime::connect(tx.clone(), icon_wake) {
                Ok(runtime) => {
                    if ready_tx.send(Ok(())).is_ok() {
                        let result = runtime.run(rx, read);
                        alive.store(false, Ordering::Release);
                        if let Err(error) = result {
                            integration_error(&tx, error);
                        }
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    integration_error(&tx, &message);
                    let _ = ready_tx.send(Err(message));
                }
            })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                wake,
                worker: Some(worker),
                events,
                running,
            }),
            other => {
                let _ = worker.join();
                Err(io::Error::other(match other {
                    Ok(Err(message)) => message,
                    _ => "thread do overlay terminou antes da inicialização".into(),
                }))
            }
        }
    }
    /// Abre o menu. `theme`: o tema do botão que o abriu (`buttons.*.theme`); `None` ou um
    /// nome que o overlay não recebeu em [`OverlayHandle::set_themes`] é o tema geral. Cada
    /// gaveta com tema próprio vence esse; a troca entre temas é uma fusão. `generation`
    /// volta no desfecho ([`DaemonEvent::Menu`]): o menu aberto, se houver, é cancelado com a
    /// geração dele. Devolve `false` se a thread do overlay já terminou (nenhum desfecho virá).
    pub fn open(
        &self,
        menu: toolbox_core::Menu,
        mode: OpenMode,
        theme: Option<String>,
        generation: u64,
    ) -> bool {
        self.mru_open(menu, mode, theme, generation, None)
    }

    /// Abre o seletor com o caminho da janela anterior para soltura sem movimento.
    pub fn mru_open(
        &self,
        menu: Menu,
        mode: OpenMode,
        theme: Option<String>,
        generation: u64,
        mru_release_target: Option<Vec<usize>>,
    ) -> bool {
        self.send(Command::Open(
            menu,
            mode,
            theme,
            generation,
            OpenRequest {
                requested: Instant::now(),
                mru_release_target,
                pad: false,
                screen_center: false,
            },
        ))
    }

    /// Abre o menu pelo controle: o analógico aponta ([`OverlayHandle::pad_aim`]) e o gatilho
    /// solto ativa ([`OverlayHandle::pad_release`]). Não pega o teclado. Devolve `false` se a
    /// thread do overlay já terminou.
    pub fn pad_open(&self, mut menu: Menu, theme: Option<String>, generation: u64) -> bool {
        label_pad_buttons(&mut menu.items);
        self.send(Command::Open(
            menu,
            OpenMode::HeldButton,
            theme,
            generation,
            OpenRequest {
                requested: Instant::now(),
                mru_release_target: None,
                pad: true,
                screen_center: false,
            },
        ))
    }

    /// Abre o seletor de janelas pelo controle, no centro da tela: o analógico direito aponta e
    /// escolhe, o esquerdo e o D-pad destacam (`A` confirma) e soltar o botão sem destaque
    /// cancela. `mode` é [`OpenMode::HeldPushOut`] (radial) ou [`OpenMode::HeldThumbnails`].
    pub fn pad_switcher_open(
        &self,
        menu: Menu,
        mode: OpenMode,
        theme: Option<String>,
        generation: u64,
    ) -> bool {
        self.send(Command::Open(
            menu,
            mode,
            theme,
            generation,
            OpenRequest {
                requested: Instant::now(),
                mru_release_target: None,
                pad: true,
                screen_center: true,
            },
        ))
    }
    /// Troca a lista do seletor de janelas aberto na geração `generation` (uma janela fechou),
    /// sem fechá-lo; os desfechos seguintes saem com `renewed`. Se ele já fechou, `renewed`
    /// recebe `Cancelled`. Devolve `false` se a thread do overlay já terminou.
    pub fn update_switcher(&self, menu: Menu, generation: u64, renewed: u64) -> bool {
        self.send(Command::UpdateSwitcher(menu, generation, renewed))
    }
    pub fn pad_aim(&self, x: f32, y: f32, source: AimSource) {
        self.send(Command::PadAim(x, y, source));
    }
    pub fn pad_right(&self, x: f32, y: f32) {
        self.send(Command::PadRight(x, y));
    }
    pub fn pad_release(&self, stay_open: bool) {
        self.send(Command::PadRelease(stay_open));
    }
    pub fn pad_confirm(&self) {
        self.send(Command::PadConfirm);
    }
    pub fn pad_cancel(&self) {
        self.send(Command::PadCancel);
    }
    pub fn pad_shortcut(&self, code: u16) {
        self.send(Command::PadShortcut(code));
    }
    /// `false` depois que o laço do overlay terminou (Wayland caiu ou `Shutdown`): nenhum menu
    /// abre mais. Vale já quando chega o `IntegrationError` do fim do laço.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }
    pub fn release_held(&self) {
        self.send(Command::Release);
    }
    pub fn close(&self) {
        self.send(Command::Close);
    }
    /// Informa se a janela ativa está em tela cheia. Nesse caso o menu abre sem pedir o teclado.
    pub fn set_fullscreen(&self, fullscreen: bool) {
        self.send(Command::SetFullscreen(fullscreen));
    }
    /// Troca o tema do menu e das pílulas. As fontes são lidas na thread do overlay, agora, e
    /// não na próxima abertura. `motion` é o movimento do tema
    /// ([`toolbox_core::Config::motion_settings`], com o tempo vezes o "Reduzir movimento" do
    /// KDE): tempo 0 abre parado, fecha na hora e não anima foco, seleção, loop nem pílula; a
    /// amplitude muda o tamanho do movimento; `loop_on` liga o loop com o menu aberto. O fundo
    /// fica no modo que o próprio tema diz (sem a chave, o disco).
    pub fn set_theme(&self, theme: &Theme, motion: MotionSettings) {
        let mode = theme.backdrop.mode.unwrap_or_default();
        self.set_themes(vec![(theme.clone(), motion, mode)]);
    }
    /// Como [`OverlayHandle::set_theme`], com todos os temas que o menu pode usar: o primeiro é
    /// o geral; os outros, os dos botões e das gavetas, cada um com o seu movimento (tempo,
    /// amplitude e loop) e o modo do fundo ([`OverlayTheme`]). Os `Skin` (as fontes) são
    /// montados na thread do overlay, os primeiros agora, e ficam num cache limitado.
    pub fn set_themes(&self, themes: Vec<OverlayTheme>) {
        self.send(Command::SetThemes(themes));
    }
    /// Mostra (ou não) a descrição ao lado do item em foco, a partir da próxima abertura ou do
    /// próximo quadro do menu aberto.
    pub fn set_descriptions(&self, show: bool) {
        self.send(Command::SetDescriptions(show));
    }
    /// Botão do controle que fecha a janela no seletor e aparece na dica
    /// ([`toolbox_core::window_switcher::pad_close_button`]).
    pub fn set_pad_close_button(&self, code: Option<u16>) {
        self.send(Command::SetPadCloseButton(code));
    }
    /// Canal da pílula de "processando", usável de qualquer thread.
    pub fn pill(&self) -> io::Result<PillHandle> {
        Ok(PillHandle {
            commands: self.commands.clone(),
            wake: Arc::new(self.wake.try_clone()?),
            theme: None,
        })
    }
    /// Entrega o comando à thread do overlay; `false` se ela já terminou.
    fn send(&self, command: Command) -> bool {
        if self.commands.send(command).is_err() {
            integration_error(&self.events, "thread do overlay indisponível");
            return false;
        }
        let mut wake = &self.wake;
        if let Err(e) = wake.write_all(&[1])
            && e.kind() != io::ErrorKind::WouldBlock
        {
            integration_error(&self.events, e);
        }
        true
    }
}
impl Drop for OverlayHandle {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            integration_error(&self.events, "panic na thread do overlay");
        }
    }
}
/// Ids dos trabalhos da pílula, únicos no processo.
static PILL_IDS: AtomicU64 = AtomicU64::new(1);

/// Mostra a pílula de "processando" (ver [`OverlayHandle::pill`]). Clonável e usável de qualquer
/// thread; sem o overlay (encerrado), não faz nada.
#[derive(Debug, Clone)]
pub struct PillHandle {
    commands: Sender<Command>,
    wake: Arc<UnixStream>,
    /// Tema das pílulas mandadas por este handle ([`PillHandle::with_theme`]).
    theme: Option<String>,
}
impl PillHandle {
    /// O mesmo canal, com as pílulas no tema `theme` (`None`, ou um nome que o overlay não
    /// recebeu em [`OverlayHandle::set_themes`]: o geral). O tema vai em cada comando: quem
    /// guarda o handle de um trabalho mantém o tema dele mesmo com outros trabalhos no meio.
    pub fn with_theme(&self, theme: Option<String>) -> PillHandle {
        PillHandle {
            theme,
            ..self.clone()
        }
    }
    /// Começa um trabalho. A pílula `label` (fixo, nunca conteúdo) aparece se ele passar de
    /// [`PILL_DELAY`] e some quando a guarda cai, em qualquer desfecho (inclusive pânico).
    /// `near_choice`: perto de onde o item do menu foi escolhido, se a escolha for recente; senão
    /// (e sempre com `false`), no centro de baixo da última saída usada.
    pub fn begin(&self, label: &'static str, near_choice: bool) -> PillGuard {
        self.start(label, near_choice, false, false)
    }
    /// Mostra o estado do ditado desde o primeiro quadro, sem acionar o medidor.
    pub fn begin_dictation_status(&self, label: &'static str) -> PillGuard {
        self.start(label, false, false, true)
    }

    /// Mostra a confirmação do ditado e as barras pelo nível do microfone.
    /// Sempre no centro de baixo da tela (a gravação vem do botão).
    /// Tem o mesmo prazo duro [`PILL_MAX`]: um fim perdido não deixa a pílula presa.
    pub fn begin_recording(&self, label: &'static str) -> PillGuard {
        self.start(label, false, true, true)
    }
    fn start(
        &self,
        label: &'static str,
        near_choice: bool,
        recording: bool,
        immediate: bool,
    ) -> PillGuard {
        let id = PILL_IDS.fetch_add(1, Ordering::Relaxed);
        let level = recording.then(mic_level::Level::default);
        let now = Instant::now();
        let since = if immediate {
            now.checked_sub(PILL_DELAY).unwrap_or(now)
        } else {
            now
        };
        let shown = self.send(Command::PillBegin {
            id,
            label,
            near: near_choice,
            since,
            recording,
            level: level.clone(),
            theme: self.theme.clone(),
        });
        // O microfone só abre se o overlay recebeu a pílula: sem ele, ninguém veria o nível.
        let meter = level.filter(|_| shown).and_then(|level| {
            let handle = self.clone();
            mic_level::Meter::start(level, move || {
                handle.send(Command::MicUnavailable);
            })
            .map_err(|_| self.send(Command::MicUnavailable))
            .ok()
        });
        PillGuard {
            handle: self.clone(),
            id,
            _meter: meter,
        }
    }
    /// Mostra o aviso de falha `text` por [`PILL_NOTICE`], sem arco e com cor de aviso. `text` é
    /// uma frase fixa montada pelo chamador (nunca conteúdo do usuário); some sozinho.
    pub fn notice(&self, text: impl Into<String>, near_choice: bool) {
        self.message(text.into(), near_choice, false, None);
    }
    /// Mostra o resultado curto `text` (a contagem, por exemplo) por [`PILL_INFO`], sem arco e
    /// com as cores da pílula de trabalho. `text` leva números, frases fixas ou o resultado
    /// pedido (o caminho da captura salva), nunca conteúdo lido do usuário; some sozinho.
    pub fn info(&self, text: impl Into<String>, near_choice: bool) {
        self.message(text.into(), near_choice, true, None);
    }
    /// Como [`PillHandle::info`], com uma amostra circular da cor `rgb` no lugar do "i": o
    /// resultado do conta-gotas. `text` é o código copiado (o resultado pedido pela pessoa).
    pub fn color(&self, text: impl Into<String>, rgb: [u8; 3], near_choice: bool) {
        self.message(text.into(), near_choice, true, Some(rgb));
    }
    fn message(&self, text: String, near: bool, info: bool, swatch: Option<[u8; 3]>) {
        let id = PILL_IDS.fetch_add(1, Ordering::Relaxed);
        self.send(Command::PillNotice {
            id,
            text,
            near,
            since: Instant::now(),
            info,
            swatch,
            theme: self.theme.clone(),
        });
    }
    /// Pílula **clicável** com `label` (frases fixas, números e, na sequência, o começo do
    /// próximo texto: só vai para a tela, nunca para o log) e um "×", no centro
    /// de baixo da tela, sem foco de teclado (`KeyboardInteractivity::None`).
    ///
    /// `on_click` é chamado no máximo uma vez, na thread do overlay (só deve repassar):
    /// [`PillOutcome::Action`] no clique, [`PillOutcome::Dismiss`] no "×" e
    /// [`PillOutcome::Expired`] passado `ttl`; em todos a pílula some. Soltar a guarda (ou outra
    /// `offer`) tira a pílula e **descarta o callback sem chamar**: o que ele guardava sai da
    /// memória.
    #[must_use = "a pílula some quando a guarda cai"]
    pub fn offer(
        &self,
        label: impl Into<String>,
        ttl: Duration,
        on_click: impl FnOnce(PillOutcome) + Send + 'static,
    ) -> PillGuard {
        let id = PILL_IDS.fetch_add(1, Ordering::Relaxed);
        self.send(Command::PillOffer {
            id,
            label: label.into(),
            offer: Offer::new(ttl, on_click),
            since: Instant::now(),
            theme: self.theme.clone(),
        });
        PillGuard {
            handle: self.clone(),
            id,
            _meter: None,
        }
    }
    /// Esconde todos os trabalhos ao recarregar a configuração.
    pub fn clear(&self) {
        self.send(Command::PillClear);
    }
    /// `false` quando o overlay já foi encerrado (o comando se perdeu).
    fn send(&self, command: Command) -> bool {
        if self.commands.send(command).is_err() {
            tracing::debug!(source = "overlay", "pílula sem overlay");
            return false;
        }
        let mut wake = &*self.wake;
        if let Err(error) = wake.write_all(&[3])
            && error.kind() != io::ErrorKind::WouldBlock
        {
            tracing::debug!(source = "overlay", %error, "pílula não acordou o overlay");
        }
        true
    }
}
/// Trabalho em andamento: a pílula dele some no `Drop`.
#[derive(Debug)]
pub struct PillGuard {
    _meter: Option<mic_level::Meter>,
    handle: PillHandle,
    id: u64,
}
impl Drop for PillGuard {
    fn drop(&mut self) {
        self.handle.send(Command::PillEnd(self.id));
    }
}

/// O que aconteceu com uma pílula clicável ([`PillHandle::offer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillOutcome {
    /// Clique na pílula.
    Action,
    /// Clique no "×".
    Dismiss,
    /// O prazo acabou sem clique.
    Expired,
}

type OfferCallback = Box<dyn FnOnce(PillOutcome) + Send>;

/// Prazo e resposta de uma pílula clicável.
#[derive(Clone)]
struct Offer {
    ttl: Duration,
    on_click: Arc<std::sync::Mutex<Option<OfferCallback>>>,
}
impl Offer {
    fn new(ttl: Duration, on_click: impl FnOnce(PillOutcome) + Send + 'static) -> Self {
        Self {
            ttl,
            on_click: Arc::new(std::sync::Mutex::new(Some(Box::new(on_click)))),
        }
    }
    fn answer(&self, outcome: PillOutcome) {
        let callback = self
            .on_click
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(callback) = callback {
            callback(outcome);
        }
    }
    fn into_op(self, id: u64, label: String, since: Instant, theme: Option<String>) -> PillOp {
        PillOp {
            id,
            label: Cow::Owned(label),
            near: false,
            since,
            notice_until: None,
            info: true,
            swatch: None,
            recording: false,
            level: None,
            choice: None,
            theme,
            offer: Some(self),
        }
    }
}
impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offer")
            .field("ttl", &self.ttl)
            .finish_non_exhaustive()
    }
}
impl PartialEq for Offer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.on_click, &other.on_click)
    }
}

/// Faixa da direita da pílula clicável onde fica o "×".
const PILL_CLOSE_W: u32 = 30;

/// O que um clique em `x` (lógico) numa pílula de largura `width` pede.
fn pill_click(x: f64, width: f64) -> PillOutcome {
    if x >= width - f64::from(PILL_CLOSE_W) {
        PillOutcome::Dismiss
    } else {
        PillOutcome::Action
    }
}

/// Desenha o "×" de dispensar na faixa da direita do quadro.
fn draw_pill_close(tile: &mut tiny_skia::Pixmap, rgba: toolbox_core::theme::Rgba, scale: f32) {
    let cx = tile.width() as f32 - (PILL_CLOSE_W as f32 / 2.0 + 2.0) * scale;
    let cy = tile.height() as f32 / 2.0;
    let r = 4.5 * scale;
    let mut path = tiny_skia::PathBuilder::new();
    path.move_to(cx - r, cy - r);
    path.line_to(cx + r, cy + r);
    path.move_to(cx + r, cy - r);
    path.line_to(cx - r, cy + r);
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(rgba.r, rgba.g, rgba.b, rgba.a);
    paint.anti_alias = true;
    let stroke = tiny_skia::Stroke {
        width: 1.8 * scale,
        line_cap: tiny_skia::LineCap::Round,
        ..tiny_skia::Stroke::default()
    };
    if let Some(path) = path.finish() {
        tile.stroke_path(
            &path,
            &paint,
            &stroke,
            tiny_skia::Transform::identity(),
            None,
        );
    }
}

/// A pílula só aparece se o trabalho passar disto: as transformações rápidas não piscam.
pub const PILL_DELAY: Duration = Duration::from_millis(150);
/// Quanto tempo o aviso de falha fica na pílula.
pub const PILL_NOTICE: Duration = Duration::from_millis(2500);
/// Quanto tempo o aviso informativo fica na pílula (dá tempo de ler três números).
pub const PILL_INFO: Duration = Duration::from_secs(4);
/// Prazo duro da pílula: passado isto, ela some sozinha mesmo sem o fim do trabalho.
pub const PILL_MAX: Duration = Duration::from_secs(90);
/// Uma escolha no menu mais velha que isto não posiciona a pílula (vai para baixo).
const PILL_CHOICE_TTL: Duration = Duration::from_secs(15);
/// O aviso de falha chega no fim do trabalho (a IA pode levar até o prazo dela): a escolha que
/// o disparou ainda vale para posicioná-lo.
const PILL_NOTICE_CHOICE_TTL: Duration = Duration::from_secs(60);
/// Idade máxima da escolha no menu que ainda posiciona `op`.
fn choice_ttl(op: &PillOp) -> Duration {
    if op.notice_until.is_some() {
        PILL_NOTICE_CHOICE_TTL
    } else {
        PILL_CHOICE_TTL
    }
}
/// Deslocamento da pílula a partir do ponto da escolha, para baixo e para a direita.
const PILL_OFFSET: f64 = 24.0;
/// Distância da pílula até a borda de baixo (acima do painel) sem posição conhecida.
const PILL_BOTTOM_MARGIN: i32 = 32;
/// Voltas por segundo do arco da pílula.
const PILL_SPIN_HZ: f32 = 1.1;
/// Ciclos por segundo das barras da pílula de gravação.
const PILL_PULSE_HZ: f32 = 0.8;

/// Um trabalho com pílula, ou um aviso de falha (`notice_until`).
#[derive(Debug, Clone, PartialEq)]
struct PillOp {
    id: u64,
    label: Cow<'static, str>,
    near: bool,
    since: Instant,
    /// Aviso: aparece já (sem o atraso) e some neste instante.
    notice_until: Option<Instant>,
    /// O aviso é informativo (azul), não de falha (âmbar).
    info: bool,
    /// Amostra de cor do conta-gotas no aviso informativo.
    swatch: Option<[u8; 3]>,
    /// Gravação: barras pelo nível do microfone, com animação como fallback.
    recording: bool,
    level: Option<mic_level::Level>,
    /// Escolha no menu que valia quando o trabalho começou: a âncora **deste** trabalho. Uma
    /// escolha posterior (outra tarefa) não move a pílula dele quando ela volta a aparecer.
    choice: Option<Choice>,
    /// Tema da pílula: o do gesto que começou o trabalho (`None`: o geral).
    theme: Option<String>,
    /// Pílula clicável: o prazo e a resposta dela.
    offer: Option<Offer>,
}
/// Trabalhos em andamento; a pílula mostra o mais recente que já passou do atraso.
#[derive(Debug, Default)]
struct PillOps {
    ops: Vec<PillOp>,
}
impl PillOps {
    fn begin(&mut self, op: PillOp) {
        // Um aviso novo substitui o anterior.
        // Uma oferta nova também substitui a anterior.
        let notice = op.notice_until.is_some();
        let offer = op.offer.is_some();
        self.ops.retain(|o| {
            o.id != op.id && !(notice && o.notice_until.is_some()) && !(offer && o.offer.is_some())
        });
        self.ops.push(op);
    }
    fn end(&mut self, id: u64) {
        self.ops.retain(|o| o.id != id);
    }
    /// A saída `output` sumiu: os trabalhos ancorados nela vão para baixo da última saída.
    fn forget_output(&mut self, output: &wl_output::WlOutput) {
        for op in &mut self.ops {
            if op
                .choice
                .as_ref()
                .is_some_and(|c| c.output.as_ref() == Some(output))
            {
                op.choice = None;
            }
        }
    }
    /// Recarga de configuração: some tudo, menos a pílula clicável (é um pedido pendente).
    fn clear_works(&mut self) {
        self.ops.retain(|o| o.offer.is_some());
    }
    /// Responde e tira a pílula clicável `id`.
    fn click(&mut self, id: u64, outcome: PillOutcome) {
        if let Some(i) = self.ops.iter().position(|o| o.id == id)
            && let Some(offer) = self.ops[i].offer.clone()
        {
            let op = self.ops.remove(i);
            let outcome = if Instant::now() >= op.since + offer.ttl {
                PillOutcome::Expired
            } else {
                outcome
            };
            offer.answer(outcome);
        }
    }
    /// Esquece os trabalhos que passaram do prazo duro.
    fn expire(&mut self, now: Instant) {
        self.ops.retain(|o| o.notice_until.is_none_or(|t| now < t));
        self.ops.retain(|o| match &o.offer {
            Some(offer) if now >= o.since + offer.ttl => {
                offer.answer(PillOutcome::Expired);
                false
            }
            _ => true,
        });
        let before = self.ops.len();
        self.ops
            .retain(|o| o.offer.is_some() || now < o.since + PILL_MAX);
        if self.ops.len() != before {
            tracing::warn!(source = "overlay", "pílula passou do prazo; escondida");
        }
    }
    /// O trabalho que a pílula deve mostrar agora.
    fn shown(&self, now: Instant) -> Option<&PillOp> {
        self.ops.iter().rev().find(|o| {
            o.offer.is_some()
                || o.notice_until.is_some_and(|t| now < t)
                || now >= o.since + PILL_DELAY
        })
    }
    /// Próximo instante em que a pílula muda sozinha (aparecer ou expirar).
    fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.ops
            .iter()
            .flat_map(|o| {
                // O prazo duro vencido precisa produzir timeout zero: pode ter vencido
                // depois de sync_pill, inclusive sem frame callback do compositor.
                let delay = o.since + PILL_DELAY;
                let end = o.since + o.offer.as_ref().map_or(PILL_MAX, |offer| offer.ttl);
                let waiting = delay > now && o.notice_until.is_none() && o.offer.is_none();
                std::iter::once(end)
                    .chain(waiting.then_some(delay))
                    .chain(o.notice_until)
            })
            .min()
    }
}

/// Onde o último item do menu foi escolhido, em coordenadas da surface (a tela inteira).
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    output: Option<wl_output::WlOutput>,
    point: (f64, f64),
    bounds: Option<(f64, f64)>,
    at: Instant,
}

/// Canto de cima à esquerda da pílula de tamanho `size` para a escolha em `p`: deslocada
/// [`PILL_OFFSET`] para baixo e para a direita, sempre inteira dentro da tela `bounds` (a ideia
/// do [`fit_center`]). Tela menor que a pílula: centrada.
fn pill_origin(p: (f64, f64), bounds: Option<(f64, f64)>, size: (f64, f64)) -> (i32, i32) {
    let want = (p.0 + PILL_OFFSET, p.1 + PILL_OFFSET);
    let Some((w, h)) = bounds else {
        return (
            want.0.max(0.0).round() as i32,
            want.1.max(0.0).round() as i32,
        );
    };
    let axis = |v: f64, len: f64, bound: f64| {
        let max = bound - len - EDGE_MARGIN;
        if max >= EDGE_MARGIN {
            v.clamp(EDGE_MARGIN, max)
        } else {
            ((bound - len) / 2.0).max(0.0)
        }
    };
    (
        axis(want.0, size.0, w).round() as i32,
        axis(want.1, size.1, h).round() as i32,
    )
}

/// Onde a surface da pílula fica.
#[derive(Debug, Clone, PartialEq)]
enum PillPlace {
    /// Canto de cima à esquerda, em pixels lógicos da saída.
    Near((i32, i32)),
    /// Centro de baixo, acima do painel.
    Bottom,
}
/// Saída e lugar da pílula do trabalho `op`, pela escolha no menu guardada nele.
fn pill_place(
    op: &PillOp,
    last_output: Option<&wl_output::WlOutput>,
    size: (f64, f64),
) -> (Option<wl_output::WlOutput>, PillPlace) {
    match op.choice.as_ref() {
        Some(c) if op.near && op.since.saturating_duration_since(c.at) <= choice_ttl(op) => (
            c.output.clone(),
            PillPlace::Near(pill_origin(c.point, c.bounds, size)),
        ),
        _ => (last_output.cloned(), PillPlace::Bottom),
    }
}

/// Ícone pedido: nome no tema (ou caminho absoluto) e lado em pixels.
type IconKey = (String, u32);
/// Limite do cache de ícones prontos; passou disso, recomeça.
const ICON_CACHE_MAX: usize = 256;

/// Carrega e rasteriza ícones numa thread auxiliar, criada no primeiro pedido.
/// A thread Wayland nunca lê disco nem rasteriza: um caminho num mount lento ou
/// um SVG caro não atrasam o 1º quadro, o fechamento nem o prazo de segurança.
/// Enquanto o ícone não chega, o item é desenhado sem ele.
#[derive(Debug)]
struct IconLoader {
    /// Lado de escrita do fd de controle do overlay (não bloqueante).
    wake: UnixStream,
    requests: Option<Sender<IconKey>>,
    results: Option<Receiver<(IconKey, Option<Arc<RadialIcon>>)>>,
    ready: HashMap<IconKey, Option<Arc<RadialIcon>>>,
    pending: HashSet<IconKey>,
    /// A thread não pôde ser criada: segue sem ícones, sem tentar a cada quadro.
    failed: bool,
}
impl IconLoader {
    fn new(wake: UnixStream) -> Self {
        Self {
            wake,
            requests: None,
            results: None,
            ready: HashMap::new(),
            pending: HashSet::new(),
            failed: false,
        }
    }
    /// Ícone pronto, se já chegou; senão pede (uma vez) e devolve `None`.
    fn lookup(&mut self, name: &str, px: u32) -> Option<Arc<RadialIcon>> {
        let key = (name.to_owned(), px);
        if let Some(icon) = self.ready.get(&key) {
            return icon.clone();
        }
        self.request(key);
        None
    }
    fn request(&mut self, key: IconKey) {
        if self.failed || self.ready.contains_key(&key) || self.pending.contains(&key) {
            return;
        }
        if self.requests.is_none() && !self.spawn() {
            return;
        }
        if let Some(requests) = &self.requests
            && requests.send(key.clone()).is_ok()
        {
            self.pending.insert(key);
        }
    }
    fn spawn(&mut self) -> bool {
        let wake = match self.wake.try_clone() {
            Ok(wake) => wake,
            Err(error) => return self.disable(error),
        };
        let (requests, worker_rx) = mpsc::channel::<IconKey>();
        let (worker_tx, results) = mpsc::channel();
        // A thread não é unida no fim: ela pode estar presa num mount lento e o
        // overlay não espera por ela. Sem o `Sender` de pedidos, `recv` falha e
        // ela termina sozinha depois do ícone atual.
        let spawned = thread::Builder::new()
            .name("toolbox-icons".into())
            .spawn(move || icon_worker(worker_rx, worker_tx, wake));
        match spawned {
            Ok(_) => {
                self.requests = Some(requests);
                self.results = Some(results);
                true
            }
            Err(error) => self.disable(error),
        }
    }
    fn disable(&mut self, error: io::Error) -> bool {
        tracing::warn!(source = "icons", %error, "thread de ícones indisponível; menu sem ícones");
        self.failed = true;
        false
    }
    /// Recolhe os ícones que chegaram; `true` se algum chegou.
    fn drain(&mut self) -> bool {
        let Some(results) = &self.results else {
            return false;
        };
        let mut any = false;
        for (key, icon) in results.try_iter() {
            self.pending.remove(&key);
            if self.ready.len() >= ICON_CACHE_MAX {
                self.ready.clear();
            }
            self.ready.insert(key, icon);
            any = true;
        }
        any
    }
}

/// Laço da thread de ícones: bloqueia em `recv` (sem polling) e acorda o overlay
/// a cada ícone pronto.
fn icon_worker(
    requests: Receiver<IconKey>,
    results: Sender<(IconKey, Option<Arc<RadialIcon>>)>,
    mut wake: UnixStream,
) {
    let mut icons = icons::Icons::new();
    for key in requests {
        let icon = icons.get(&key.0, key.1);
        if results.send((key, icon)).is_err() {
            return;
        }
        // `WouldBlock` = já há bytes pendentes, o laço vai acordar de qualquer jeito.
        if let Err(error) = wake.write_all(&[2])
            && error.kind() != io::ErrorKind::WouldBlock
        {
            tracing::debug!(source = "icons", %error, "overlay não pôde ser acordado");
            return;
        }
    }
}

fn integration_error(tx: &Sender<DaemonEvent>, error: impl std::fmt::Display) {
    let message = error.to_string();
    tracing::error!(source="overlay",%message,"integração indisponível");
    let _ = tx.send(DaemonEvent::IntegrationError {
        source: "overlay",
        message,
    });
}
fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

/// Adiantamento da animação de abertura: o 1º quadro do anel já sai com ~8% do
/// trajeto (opacidade ~20%), em vez de t ≈ 0, que o `render` desenha transparente.
/// Sem ele, o 1º quadro visível era o seguinte, um vblank inteiro depois.
const ANIMATION_HEAD_START: Duration = Duration::from_millis(10);

/// Instante de referência da animação que começa agora, com o adiantamento.
fn animation_start(now: Instant) -> Instant {
    now.checked_sub(ANIMATION_HEAD_START).unwrap_or(now)
}

/// Fechamento animado: o desfecho já foi entregue ao daemon (a ação roda e a captura solta
/// o botão na hora) e a surface, sem região de entrada, só desenha até `until`.
#[derive(Debug)]
struct Closing {
    session: Session,
    since: Instant,
    until: Instant,
    /// O desfecho foi uma escolha: o item em foco anima a seleção.
    chosen: bool,
    /// Tempo de foco do item no instante em que fechou (o ciclo do foco congela ali).
    focus_ms: f32,
}

impl Closing {
    fn elapsed_ms(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.since).as_secs_f32() * 1000.0
    }
    fn done(&self, now: Instant) -> bool {
        now >= self.until
    }
}

/// Instante do quadro do menu: aberto (desde a abertura e desde o foco) ou fechando (com o
/// foco congelado no instante em que fechou e a seleção, se foi uma escolha).
fn menu_frame(session: &Session, closing: Option<&Closing>, now: Instant) -> MenuFrame {
    match closing {
        None => MenuFrame {
            since_open_ms: now
                .saturating_duration_since(session.animation)
                .as_secs_f32()
                * 1000.0,
            since_focus_ms: session.focus_ms(now),
            closing_ms: None,
            chosen: false,
        },
        Some(c) => MenuFrame {
            since_open_ms: 0.0,
            since_focus_ms: c.focus_ms,
            closing_ms: Some(c.elapsed_ms(now)),
            chosen: c.chosen,
        },
    }
}

/// Fecha a sessão: o desfecho sai já, antes de qualquer quadro do fechamento. Devolve o
/// fechamento a animar, se houver o que desenhar (menu já posto na tela e `close_ms` > 0).
fn begin_close(
    session: Option<Session>,
    outcome: Option<MenuOutcome>,
    close_ms: impl FnOnce(&Session) -> f32,
    now: Instant,
    tx: &Sender<DaemonEvent>,
) -> Option<Closing> {
    let session = session?;
    let chosen = matches!(outcome, Some(MenuOutcome::Selected(_)));
    if let Some(outcome) = outcome {
        let _ = tx.send(DaemonEvent::Menu {
            generation: session.generation,
            outcome,
        });
    }
    session.center?;
    let ms = close_ms(&session);
    if ms.is_nan() || ms <= 0.0 {
        return None;
    }
    Some(Closing {
        since: now,
        until: now + Duration::from_secs_f32(ms / 1000.0),
        chosen,
        focus_ms: session.focus_ms(now),
        session,
    })
}

/// Temas que chegaram durante a animação de fechar ([`App::end_closing`] os aplica no fim dela,
/// ou na abertura seguinte, que passa pelo mesmo fim): o fechamento termina no tema em que
/// começou. Só o último envio vale.
#[derive(Default)]
struct PendingThemes(Option<Vec<OverlayTheme>>);
impl PendingThemes {
    /// Com um fechamento em curso, guarda os temas e devolve `None`; sem ele, devolve-os para
    /// entrarem já.
    fn offer(&mut self, closing: bool, themes: Vec<OverlayTheme>) -> Option<Vec<OverlayTheme>> {
        if closing {
            self.0 = Some(themes);
            None
        } else {
            Some(themes)
        }
    }
    fn take(&mut self) -> Option<Vec<OverlayTheme>> {
        self.0.take()
    }
}

/// Estabilização do analógico direito: a mesma fatia por este tempo ativa o item. Os eixos X e Y
/// chegam em eventos separados e o dedo ainda está chegando ao lugar. É por tempo, e não por
/// número de leituras, porque o kernel só manda evento quando o valor muda: um analógico parado
/// depois de duas leituras nunca daria a terceira.
const PAD_STABLE_FOR: Duration = Duration::from_millis(30);
/// Seletor de janelas radial: o analógico direito só "empurrado até o fim" (módulo a partir
/// daqui) abre as janelas do app; abaixo disso, a escolha vale o app (janela mais recente).
const PAD_PUSH_OUT: f32 = 0.9;
/// Espera da escolha parcial do analógico direito no seletor radial: dá tempo de o dedo chegar
/// ao fim do curso antes de a escolha valer.
const PAD_PARTIAL_SETTLE: Duration = Duration::from_millis(120);
/// Quantos comandos do controle esperam o centro do menu (a espera dura ~300 ms).
const PAD_QUEUE_MAX: usize = 64;

/// Comando do controle que chegou antes de o menu ter centro.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PadCmd {
    Aim(f32, f32, AimSource),
    Confirm,
    Shortcut(u16),
    /// A soltura guarda o `stay_open` que valia quando chegou.
    Release(bool),
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    None,
    Changed,
    Selected(Vec<usize>),
    /// Item disparado mantendo o menu aberto (ex.: volume por clique, tecla ou roda).
    Triggered {
        path: Vec<usize>,
        action: Option<Action>,
    },
    /// Seletor de janelas: fechar a janela do item em `path` (o seletor segue aberto).
    CloseWindow(Vec<usize>),
    Cancelled,
}

/// O menu não pode abrir no modo `mode`: as miniaturas só aceitam janelas válidas.
fn menu_invalid(menu: &Menu, mode: OpenMode) -> bool {
    if mode == OpenMode::HeldThumbnails {
        menu.items.is_empty()
            || menu.items.iter().any(|item| {
                !matches!(&item.action, Some(action @ Action::FocusWindow { .. }) if action.validate().is_ok())
            })
    } else {
        menu.validate().is_err()
    }
}

/// Botão do controle que fecha a janela no seletor enquanto a configuração não diz outro: `X`.
const PAD_CLOSE_DEFAULT: u16 = 0x133;
/// Depois de uma lista nova, quanto esperar antes de aceitar outro pedido de fechar.
const CLOSE_GRACE: Duration = Duration::from_millis(300);
/// Distância (px lógicos) do centro do anel até o topo da dica de fechar do seletor radial: logo
/// fora do anel.
const HINT_ANCHOR: f64 = 208.0;
/// Folga entre a dica de fechar e a descrição que estiver no caminho.
const HINT_GAP: f64 = 8.0;

/// Ids das janelas de um item e das gavetas dele.
fn window_ids<'a>(item: &'a MenuItem, out: &mut Vec<&'a str>) {
    if let Some(Action::FocusWindow { id }) = &item.action {
        out.push(id);
    }
    for child in &item.items {
        window_ids(child, out);
    }
}

/// O caminho `path` (gavetas abertas em `old`) na lista `new`: cada gaveta é achada pelas
/// janelas dela, porque fechar uma janela reordena os apps e outra gaveta pode ocupar o mesmo
/// índice. Para no primeiro nível sem gaveta correspondente (ela virou um item ou sumiu).
fn same_drawer_path(old: &Menu, new: &Menu, path: &[usize]) -> Vec<usize> {
    let mut found = Vec::new();
    for depth in 0..path.len() {
        let Some(open) = old.item_at(&path[..=depth]) else {
            break;
        };
        let mut wanted = Vec::new();
        window_ids(open, &mut wanted);
        let siblings: &[MenuItem] = if found.is_empty() {
            &new.items
        } else {
            match new.item_at(&found) {
                Some(item) => &item.items,
                None => break,
            }
        };
        let Some(index) = siblings.iter().position(|item| {
            let mut ids = Vec::new();
            window_ids(item, &mut ids);
            item.is_submenu() && ids.iter().any(|id| wanted.contains(id))
        }) else {
            break;
        };
        found.push(index);
    }
    found
}

/// O que fazer com a lista nova do seletor `generation` ([`App::update_switcher`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitcherUpdate {
    /// O seletor está aberto e a lista cabe nele: troca.
    Replace,
    /// O seletor está aberto, mas a lista não pode ser mostrada (vazia ou inválida): ele fecha,
    /// com o `Cancelled` na geração nova.
    Close,
    /// Esse seletor já fechou, ou outro menu está na tela: só a geração nova recebe o
    /// `Cancelled`, porque o daemon já está nela.
    Refuse,
}

fn switcher_update(
    session: Option<&Session>,
    closing: bool,
    menu: &Menu,
    generation: u64,
) -> SwitcherUpdate {
    match session {
        Some(s) if !closing && s.generation == generation && s.is_switcher() => {
            if menu.items.is_empty() || menu_invalid(menu, s.mode) {
                SwitcherUpdate::Close
            } else {
                SwitcherUpdate::Replace
            }
        }
        _ => SwitcherUpdate::Refuse,
    }
}

/// Dica de fechar do seletor radial ("Apps e janelas"), sempre visível com ele aberto, com ou
/// sem `show_descriptions`. As miniaturas têm a linha de ajuda delas; os outros menus, nenhuma.
fn switcher_hint(session: Option<&Session>, pad_close: Option<u16>) -> Option<String> {
    session
        .filter(|s| s.mode == OpenMode::HeldPushOut)
        .map(|_| toolbox_core::window_switcher::close_hint(pad_close))
}

/// Canto superior esquerdo da dica de fechar (`size`, px lógicos) do anel em `center`: centrada
/// logo abaixo do anel; abaixo da `description` (x, y, largura, altura) se ela estiver na faixa;
/// em cima do anel se não couber embaixo. Por fim, encaixada na tela.
fn hint_origin(
    center: (f64, f64),
    size: (f64, f64),
    description: Option<(f64, f64, f64, f64)>,
    bounds: Option<(f64, f64)>,
) -> (f64, f64) {
    let x = center.0 - size.0 / 2.0;
    let mut y = center.1 + HINT_ANCHOR;
    if let Some((dx, dy, dw, dh)) = description {
        let across = dx < x + size.0 && x < dx + dw;
        let along = dy < y + size.1 && y < dy + dh;
        if across && along {
            y = dy + dh + HINT_GAP;
        }
    }
    if let Some((_, height)) = bounds
        && y + size.1 + EDGE_MARGIN > height
    {
        y = center.1 - HINT_ANCHOR - size.1;
    }
    fit_box((x, y), size, bounds)
}

/// Tecla reconhecida com o menu aberto (nunca vai para o log).
#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuKey {
    Escape,
    Item(String),
}

/// No menu aberto pelo controle, o item com atalho mostra o nome do botão (`Copiar · X`) onde o
/// teclado mostraria a tecla. Só o texto exibido muda: o caminho de índices continua o mesmo.
fn label_pad_buttons(items: &mut [MenuItem]) {
    for item in items {
        if let Some(code) = item.pad_button {
            item.label = format!(
                "{} · {}",
                item.label,
                toolbox_core::menu::pad_button_name(code)
            );
        }
        label_pad_buttons(&mut item.items);
    }
}

/// Política de foco de teclado da surface do menu: só pede teclado quando o menu está aberto e
/// já recebeu `wl_pointer.enter` na saída do cursor; fora disso (fechado, sondagem, fechando ou
/// pílula), sempre `None`.
///
/// Com a janela ativa em tela cheia (jogo, vídeo) o menu nunca pede o teclado: o jogo não perde
/// o foco, não pausa nem minimiza. Em troca, Esc e as teclas de item não valem; soltar no centro
/// ou o clique direito cancelam.
fn keyboard_interactivity_for(
    session_open: bool,
    entered: bool,
    fullscreen: bool,
) -> KeyboardInteractivity {
    if session_open && entered && !fullscreen {
        KeyboardInteractivity::Exclusive
    } else {
        KeyboardInteractivity::None
    }
}

/// Converte um keysym Wayland e o estado de modificadores do `wl_keyboard` numa tecla do menu.
/// Esc sempre fecha; combinações com `Ctrl`, `Alt`, `Shift`, `Meta` (ordem canônica) + `a`–`z`,
/// `0`–`9`, `F1`–`F12`, setas, `Space` ou `Enter` casam o item. `Tab` nunca dispara item e
/// nenhuma tecla vai para o log.
fn menu_key_from_keysym(keysym: Keysym, modifiers: &Modifiers) -> Option<MenuKey> {
    if keysym == Keysym::Escape {
        return Some(MenuKey::Escape);
    }
    let has_mods = modifiers.ctrl || modifiers.alt || modifiers.shift || modifiers.logo;
    let raw = keysym.raw();
    let base = if (Keysym::a.raw()..=Keysym::z.raw()).contains(&raw) {
        let ch = if has_mods {
            (raw as u8).to_ascii_uppercase()
        } else {
            raw as u8
        } as char;
        ch.to_string()
    } else if (Keysym::A.raw()..=Keysym::Z.raw()).contains(&raw) {
        let ch = if has_mods {
            raw as u8
        } else {
            (raw as u8).to_ascii_lowercase()
        } as char;
        ch.to_string()
    } else if (Keysym::_0.raw()..=Keysym::_9.raw()).contains(&raw) {
        ((raw as u8) as char).to_string()
    } else if (Keysym::F1.raw()..=Keysym::F12.raw()).contains(&raw) {
        let n = raw - Keysym::F1.raw() + 1;
        format!("F{n}")
    } else {
        match keysym {
            Keysym::Up => "Up".into(),
            Keysym::Down => "Down".into(),
            Keysym::Left => "Left".into(),
            Keysym::Right => "Right".into(),
            Keysym::space => "Space".into(),
            Keysym::Return | Keysym::KP_Enter => "Enter".into(),
            _ => return None,
        }
    };
    Some(MenuKey::Item(format_menu_combo(modifiers, &base)))
}

fn format_menu_combo(modifiers: &Modifiers, base: &str) -> String {
    let mut out = String::new();
    for (on, name) in [
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (modifiers.logo, "Meta"),
    ] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(base);
    out
}

/// Converte um evento do `wl_keyboard` da própria surface numa tecla do menu. Quando Shift está
/// segurado, o XKB traduz a linha numérica em símbolos (`!`, `@`, …), então o `raw_code` do
/// próprio evento recupera o dígito `0`–`9`.
fn menu_key_from_event(event: &KeyEvent, modifiers: &Modifiers) -> Option<MenuKey> {
    if let Some(key) = menu_key_from_keysym(event.keysym, modifiers) {
        return Some(key);
    }
    if modifiers.shift {
        let digit = match event.raw_code {
            2..=10 => Some((b'1' + (event.raw_code as u8 - 2)) as char),
            11 => Some('0'),
            _ => None,
        };
        if let Some(d) = digit {
            let mut buf = [0u8; 4];
            let base = d.encode_utf8(&mut buf);
            return Some(MenuKey::Item(format_menu_combo(modifiers, base)));
        }
    }
    None
}

/// Trata uma tecla para a sessão aberta; com o menu fechado (`None`), nada acontece.
#[cfg(test)]
fn key_for_session(
    session: Option<&mut Session>,
    keysym: Keysym,
    modifiers: &Modifiers,
) -> Decision {
    let Some(session) = session else {
        return Decision::None;
    };
    let Some(key) = menu_key_from_keysym(keysym, modifiers) else {
        return Decision::None;
    };
    session.key_press(key)
}
/// Folga mínima do anel até a borda da tela, em pixels lógicos.
const EDGE_MARGIN: f64 = 8.0;
/// Quanto o ponteiro precisa andar, depois de o menu abrir deslocado da borda, para a
/// posição dele valer como escolha.
const SHIFT_SLOP: f64 = 6.0;

/// Meia largura do desenho do menu (anel, ícones e rótulos) mais a folga da borda.
fn menu_extent(n_items: usize) -> f64 {
    f64::from(layout(n_items, 1.0).center.0) + EDGE_MARGIN
}

/// Centro do menu para o ponteiro em `p`: o próprio `p`, ou o ponto mais próximo dele em que o
/// menu cabe inteiro na tela `bounds`. Tela menor que o menu: centro da tela.
fn fit_center(p: (f64, f64), bounds: Option<(f64, f64)>, extent: f64) -> (f64, f64) {
    let Some((w, h)) = bounds else {
        return p;
    };
    let axis = |v: f64, size: f64| {
        if size >= 2.0 * extent {
            v.clamp(extent, size - extent)
        } else {
            size / 2.0
        }
    };
    (axis(p.0, w), axis(p.1, h))
}

/// Canto superior esquerdo de uma caixa `size` que quer ficar em `p`, empurrado para dentro da
/// tela `bounds` com a folga [`EDGE_MARGIN`] (a ideia do [`fit_center`]). Tela menor que a
/// caixa: centrada.
fn fit_box(p: (f64, f64), size: (f64, f64), bounds: Option<(f64, f64)>) -> (f64, f64) {
    let Some((w, h)) = bounds else {
        return p;
    };
    let axis = |v: f64, len: f64, screen: f64| {
        if screen >= len + 2.0 * EDGE_MARGIN {
            v.clamp(EDGE_MARGIN, screen - len - EDGE_MARGIN)
        } else {
            (screen - len) / 2.0
        }
    };
    (axis(p.0, size.0, w), axis(p.1, size.1, h))
}

/// Quantos `Skin` ficam montados ao mesmo tempo (cada um guarda as fontes e as camadas do
/// menu parado): o geral, o da gaveta, o do nível de onde a fusão vem e o da pílula.
const SKIN_CACHE: usize = 4;

/// Os temas que o menu e as pílulas podem usar, e os `Skin` deles já montados.
#[derive(Debug)]
struct Skins {
    /// Nome do tema geral: vale sem botão nem gaveta com tema, e no lugar de um nome
    /// desconhecido.
    general: String,
    /// Cada tema com o movimento dele (tempo, amplitude e loop).
    themes: HashMap<String, (Theme, MotionSettings)>,
    /// O modo do fundo de cada tema, à parte: a pílula não o usa ([`Skins::same_as`]).
    backdrops: HashMap<String, BackdropMode>,
    /// Montados, com o instante do último uso: lotado, o menos usado dá lugar ao novo, no
    /// mesmo índice (os outros índices continuam valendo).
    built: Vec<(String, Skin, u64)>,
    uses: u64,
    /// Visual de pílula de cada tema usado por um item ([`MenuItem::pill_theme`]), montado
    /// na primeira vez (as fontes vêm daí).
    looks: HashMap<String, Arc<ItemLook>>,
}
impl Skins {
    /// `themes`: o primeiro é o geral (sem nenhum, o padrão do ToolBox). Monta já os primeiros
    /// (as fontes são lidas agora, não na abertura do menu).
    fn new(themes: Vec<OverlayTheme>) -> Self {
        let mut themes = themes;
        if themes.is_empty() {
            themes.push((
                Theme::toolbox(),
                MotionSettings::default(),
                BackdropMode::default(),
            ));
        }
        let general = themes[0].0.name.clone();
        let names: Vec<String> = themes.iter().map(|(t, ..)| t.name.clone()).collect();
        let backdrops = themes
            .iter()
            .map(|(t, _, mode)| (t.name.clone(), *mode))
            .collect();
        let mut skins = Self {
            general,
            themes: themes
                .into_iter()
                .map(|(t, motion, _)| (t.name.clone(), (t, motion)))
                .collect(),
            backdrops,
            built: Vec::new(),
            uses: 0,
            looks: HashMap::new(),
        };
        for name in names.iter().take(SKIN_CACHE) {
            skins.index(Some(name));
        }
        skins
    }
    /// Nome em vigor para `name`: ele mesmo, se o overlay conhece o tema; senão (ou sem nome),
    /// o geral.
    fn known<'a>(&'a self, name: Option<&'a str>) -> &'a str {
        match name {
            Some(name) if self.themes.contains_key(name) => name,
            _ => &self.general,
        }
    }
    /// Índice em `built` do `Skin` de `name` ([`Skins::known`]), montado agora se preciso. O
    /// índice vale até montar outro; quem precisa de dois pede os dois antes de usar.
    fn index(&mut self, name: Option<&str>) -> usize {
        let name = self.known(name).to_owned();
        self.uses += 1;
        if let Some(i) = self.built.iter().position(|(n, ..)| *n == name) {
            self.built[i].2 = self.uses;
            return i;
        }
        let (theme, motion) = self
            .themes
            .get(&name)
            .cloned()
            .unwrap_or_else(|| (Theme::toolbox(), MotionSettings::default()));
        let mode = self.backdrops.get(&name).copied().unwrap_or_default();
        let letter = theme.backdrop.letter(mode);
        let mut skin = Skin::new(theme);
        skin.set_motion_loop(motion.loop_on);
        skin.set_motion(motion.time_scale, motion.amplitude);
        skin.set_backdrop(mode, letter);
        let entry = (name, skin, self.uses);
        if self.built.len() < SKIN_CACHE {
            self.built.push(entry);
            return self.built.len() - 1;
        }
        let oldest = self
            .built
            .iter()
            .enumerate()
            .min_by_key(|(_, (.., used))| *used)
            .map_or(0, |(i, _)| i);
        self.built[oldest] = entry;
        oldest
    }
    fn get(&self, index: usize) -> &Skin {
        &self.built[index].1
    }
    /// `name` resolve para o mesmo tema, com o mesmo movimento (tempo, amplitude e loop),
    /// aqui e em `other`: o que se desenha nele não muda (ex.: a pílula na troca de temas). O
    /// modo do fundo não conta: a pílula não o desenha.
    fn same_as(&self, other: &Skins, name: Option<&str>) -> bool {
        self.themes.get(self.known(name)) == other.themes.get(other.known(name))
    }
    fn get_mut(&mut self, index: usize) -> &mut Skin {
        &mut self.built[index].1
    }
    /// O `Skin` de `name`, montado se preciso.
    fn skin(&mut self, name: Option<&str>) -> &mut Skin {
        let index = self.index(name);
        self.get_mut(index)
    }
    /// O `Skin` que desenha uma pílula de trabalho ou aviso pedida no tema `name`.
    fn pill(&mut self, name: Option<&str>) -> &Skin {
        let index = self.index(name);
        self.get(index)
    }
    /// Tema da pílula de `item` no menu, se ele tem um que o overlay conhece; senão o item
    /// segue o tema do nível.
    fn pill_theme(&self, item: &MenuItem) -> Option<&Theme> {
        let name = item.pill_theme()?;
        self.themes.get(name).map(|(theme, _)| theme)
    }
    /// Visual próprio de cada item de um nível, para [`Skin::set_item_looks`].
    fn item_looks(&mut self, items: &[MenuItem]) -> Vec<Option<Arc<ItemLook>>> {
        items
            .iter()
            .map(|item| {
                let theme = self.pill_theme(item)?;
                let name = theme.name.clone();
                if let Some(look) = self.looks.get(&name) {
                    return Some(look.clone());
                }
                let look = Arc::new(ItemLook::new(theme.clone()));
                self.looks.insert(name, look.clone());
                Some(look)
            })
            .collect()
    }
}

/// Destaque próprio de cada item de um nível, para [`Skin::set_highlights`].
fn highlights(items: &[MenuItem]) -> Vec<Highlight> {
    items
        .iter()
        .map(|item| {
            let own = item.effective_highlight();
            Highlight {
                color: own.color,
                shape: own.shape,
            }
        })
        .collect()
}

/// Depois de uma fusão, a abertura do nível novo já conta como feita há este tempo (mais que
/// qualquer abertura, na intensidade máxima).
const OPEN_SETTLED: Duration = Duration::from_secs(60);

/// O nível de onde o menu acabou de sair (ao entrar numa gaveta ou voltar).
#[derive(Debug, Clone, PartialEq)]
struct LevelFrom {
    path: Vec<usize>,
    center: Option<(f64, f64)>,
    theme: String,
    /// Tempo desde a abertura dele, congelado na saída.
    open_ms: f32,
}

/// Fusão em curso: o nível anterior (de outro tema) se dissolve enquanto o novo aparece.
#[derive(Debug, Clone)]
struct Fusion {
    from: LevelFrom,
    since: Instant,
    ms: f32,
}
impl Fusion {
    fn elapsed_ms(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.since).as_secs_f32() * 1000.0
    }
}

#[derive(Debug)]
struct Session {
    glyph_sizes: std::collections::HashSet<(Vec<usize>, u32)>,
    glyphs: std::collections::HashMap<(Vec<usize>, usize, u32), Option<Arc<RadialIcon>>>,
    menu: Menu,
    path: Vec<usize>,
    mode: OpenMode,
    /// Centro do anel. Perto da borda, fica deslocado do ponteiro para o menu caber na tela.
    center: Option<(f64, f64)>,
    /// Onde estava o ponteiro quando o centro foi definido.
    anchor: Option<(f64, f64)>,
    /// Tamanho lógico da surface (a tela do cursor), quando já configurada.
    bounds: Option<(f64, f64)>,
    /// Layout das miniaturas: só é refeito quando muda a saída ou o número de cartões.
    thumbnail_layout_cache: ThumbnailLayoutCache,
    cursor: Option<(f64, f64)>,
    pending_release: bool,
    mru_release_target: Option<Vec<usize>>,
    animation: Instant,
    /// Item em foco no último quadro, com o nível (gaveta) em que está, e desde quando (o
    /// ciclo do foco conta daqui). O nível entra na identidade: ao entrar numa gaveta ou
    /// voltar com o mesmo índice sob o cursor, o item é outro e o ciclo recomeça.
    focused: Option<(Vec<usize>, usize)>,
    focus_since: Instant,
    /// Tema do menu fora das gavetas com tema: o do botão que o abriu, ou o geral.
    root_theme: String,
    /// Tema do nível visível ([`Session::theme_at`]).
    level_theme: String,
    /// O nível mudou e o tema dele ainda não foi resolvido ([`Session::settle_level`]).
    level_change: Option<LevelFrom>,
    /// Fusão em curso com o nível anterior, de outro tema.
    fusion: Option<Fusion>,
    /// Geração do menu, mandada pelo daemon na abertura e devolvida no desfecho.
    generation: u64,
    /// Já acionou um item repetível (volume) enquanto segurava o botão lateral: soltar o botão
    /// fecha o menu sem disparar outro item.
    triggered_while_held: bool,
    /// Piscar de confirmação de um item que não fecha o menu: nível, índice e instante.
    pulse: Option<(Vec<usize>, usize, Instant)>,
    /// Acumulador de rolagem contínua (touchpad) sobre um item de volume.
    wheel_accum: f64,
    thumbnail_page: usize,
    thumbnail_focus: Option<usize>,
    /// Aberto pelo controle: a direção vem do analógico, não do ponteiro, e o teclado não é
    /// pedido.
    pad: bool,
    /// Comandos do controle que chegaram antes de o menu ter centro (o ponteiro ainda não
    /// entrou), na ordem: valem, um a um, assim que o centro existir ([`Session::pad_replay`]).
    pad_queue: Vec<PadCmd>,
    /// Origem da última direção do controle: só o analógico direito ativa sozinho.
    pad_source: AimSource,
    /// Fatia (do nível atual) que o analógico direito aponta desde `.1`; vira uma ativação
    /// depois de [`PAD_STABLE_FOR`] na mesma fatia.
    pad_stable: Option<(usize, Instant)>,
    /// O analógico direito só ativa de novo depois de voltar à zona morta. Começa desarmado: o
    /// primeiro `Right` do gesto (sempre enviado ao abrir) arma, se ele estiver no centro.
    pad_armed: bool,
    /// Abre no centro da tela, ignorando onde o ponteiro entrou.
    screen_center: bool,
    /// Módulo da última leitura do analógico direito (0 = no centro).
    pad_mag: f32,
    /// Miniaturas: o D-pad anda um cartão por empurrão; só volta a andar depois de passar pelo
    /// centro.
    pad_neutral: bool,
    /// Botão do controle que fecha a janela em foco no seletor
    /// ([`toolbox_core::window_switcher::pad_close_button`]); `None`: nenhum.
    pad_close: Option<u16>,
    /// Logo depois de uma lista nova, o item apontado já é outra janela: fechar de novo só
    /// vale a partir daqui ([`CLOSE_GRACE`]), para um toque duplo não fechar a vizinha.
    close_blocked_until: Option<Instant>,
}
impl Session {
    #[cfg(test)]
    fn new(menu: Menu, mode: OpenMode) -> Self {
        Self::with_theme(menu, mode, String::new())
    }
    /// Sessão do menu `menu`, com `root_theme` fora das gavetas com tema.
    fn with_theme(menu: Menu, mode: OpenMode, root_theme: String) -> Self {
        Self {
            level_theme: root_theme.clone(),
            root_theme,
            level_change: None,
            fusion: None,
            generation: 0,
            triggered_while_held: false,
            pulse: None,
            wheel_accum: 0.0,
            thumbnail_page: 0,
            thumbnail_focus: None,
            menu,
            glyphs: Default::default(),
            glyph_sizes: Default::default(),
            path: vec![],
            mode,
            center: None,
            anchor: None,
            bounds: None,
            thumbnail_layout_cache: ThumbnailLayoutCache::default(),
            cursor: None,
            pending_release: false,
            mru_release_target: None,
            pad: false,
            pad_queue: Vec::new(),
            pad_source: AimSource::Left,
            pad_stable: None,
            pad_armed: false,
            screen_center: false,
            pad_mag: 0.0,
            pad_neutral: true,
            pad_close: Some(PAD_CLOSE_DEFAULT),
            close_blocked_until: None,
            animation: Instant::now(),
            focused: None,
            focus_since: Instant::now(),
        }
    }
    /// Resolve apenas o nível visível, uma vez por caminho e tamanho.
    /// Ícones do nível no tamanho `px`: cada item com os ícones do tema da pílula dele
    /// ([`Skins::pill_theme`]) ou, sem tema próprio, os de `theme` (o do nível).
    fn prepare_glyphs(&mut self, theme: &Theme, skins: &Skins, px: u32) {
        if self
            .glyph_sizes
            .iter()
            .any(|(path, size)| path == &self.path && *size == px)
        {
            return;
        }
        let resolved: Vec<_> = self
            .items()
            .iter()
            .enumerate()
            .map(|(index, item)| {
                (
                    (self.path.clone(), index, px),
                    icons::action_glyph(item, skins.pill_theme(item).unwrap_or(theme), px, index),
                )
            })
            .collect();
        self.glyphs.extend(resolved);
        self.glyph_sizes.insert((self.path.clone(), px));
    }

    /// Anota a troca de item em foco: o ciclo do foco recomeça no item novo.
    fn track_focus(&mut self, now: Instant) {
        let index = match self.selection() {
            Hit::Item(i) => Some(i),
            _ => None,
        };
        let same = match (&self.focused, index) {
            (Some((path, i)), Some(j)) => *i == j && *path == self.path,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.focused = index.map(|i| (self.path.clone(), i));
            self.focus_since = now;
        }
    }
    fn focus_ms(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.focus_since)
            .as_secs_f32()
            * 1000.0
    }
    fn items(&self) -> &[MenuItem] {
        if self.mode == OpenMode::HeldThumbnails {
            let offset = self.thumbnail_page * THUMBNAILS_PER_PAGE;
            let end = (offset + THUMBNAILS_PER_PAGE).min(self.menu.items.len());
            return &self.menu.items[offset..end];
        }
        self.items_at(&self.path)
    }
    fn thumbnail_layout(&self) -> Option<ThumbnailLayout> {
        let (width, height) = self.bounds?;
        Some(
            self.thumbnail_layout_cache
                .get(width as f32, height as f32, self.items().len()),
        )
    }

    fn thumbnail_pages(&self) -> usize {
        self.menu.items.len().div_ceil(THUMBNAILS_PER_PAGE)
    }

    fn point_thumbnail(&self, retained: Option<usize>) -> Option<usize> {
        if self.waiting_first_move() {
            return None;
        }
        let layout = self.thumbnail_layout()?;
        let (x, y) = self.cursor?;
        let point = (x as f32, y as f32);
        layout
            .pointed(point)
            .or_else(|| retained.filter(|&i| layout.retains_focus(i, point)))
    }

    /// Itens do nível `path` (vazio: a raiz).
    fn items_at(&self, path: &[usize]) -> &[MenuItem] {
        if path.is_empty() {
            &self.menu.items
        } else {
            self.menu
                .item_at(path)
                .map(|i| i.items.as_slice())
                .unwrap_or_default()
        }
    }
    /// Tema do nível `path`: a gaveta mais funda com tema, ou o da raiz (botão ou geral).
    fn theme_at(&self, path: &[usize]) -> String {
        toolbox_core::menu::effective_theme(
            &self.menu,
            path,
            Some(&self.root_theme),
            &self.root_theme,
        )
        .to_owned()
    }
    /// O nível visível, antes de sair dele.
    fn level_from(&self, now: Instant) -> LevelFrom {
        LevelFrom {
            path: self.path.clone(),
            center: self.center,
            theme: self.level_theme.clone(),
            open_ms: now.saturating_duration_since(self.animation).as_secs_f32() * 1000.0,
        }
    }
    /// Resolve o tema do nível em que o menu acabou de entrar. Se mudou, começa a fusão com o
    /// nível anterior, de `fusion_ms(tema novo)` ms; 0 é a troca seca, com a abertura normal.
    /// Toda mudança de nível encerra a fusão anterior. Devolve se o tema mudou.
    fn settle_level(&mut self, now: Instant, fusion_ms: impl FnOnce(&str) -> f32) -> bool {
        let Some(from) = self.level_change.take() else {
            return false;
        };
        self.fusion = None;
        let theme = self.theme_at(&self.path);
        if theme == from.theme {
            return false;
        }
        self.level_theme = theme;
        let ms = fusion_ms(&self.level_theme);
        if ms.is_finite() && ms > 0.0 {
            self.fusion = Some(Fusion {
                from,
                since: now,
                ms,
            });
            // A fusão é a entrada do nível novo: a abertura dele já conta como feita.
            self.animation = now.checked_sub(OPEN_SETTLED).unwrap_or(now);
        }
        true
    }
    /// Instante da fusão em curso, se ainda não acabou.
    fn fusion_look(&self, now: Instant) -> Option<(toolbox_radial::FusionLook, &LevelFrom)> {
        let f = self.fusion.as_ref()?;
        toolbox_radial::fusion_look(f.elapsed_ms(now), f.ms).map(|look| (look, &f.from))
    }
    fn delta(&self) -> Option<(f32, f32)> {
        self.center
            .zip(self.cursor)
            .map(|(c, p)| ((p.0 - c.0) as f32, (p.1 - c.1) as f32))
    }
    /// Põe o centro do menu (ou do submenu) para o ponteiro em `p`.
    fn place(&mut self, p: (f64, f64)) {
        self.anchor = Some(p);
        self.center = if self.mode == OpenMode::HeldThumbnails {
            self.bounds.map(|(w, h)| (w / 2.0, h / 2.0))
        } else {
            Some(fit_center(p, self.bounds, menu_extent(self.items().len())))
        };
    }
    /// Menu deslocado da borda e ponteiro ainda parado onde estava ao abrir: nada escolhido.
    /// Sem isso, abrir colado na borda já marcaria um item, e soltar sem mexer o escolheria.
    fn waiting_first_move(&self) -> bool {
        match (self.anchor, self.center, self.cursor) {
            (Some(a), Some(c), Some(p)) => a != c && (p.0 - a.0).hypot(p.1 - a.1) < SHIFT_SLOP,
            _ => false,
        }
    }
    fn selection(&self) -> Hit {
        if self.mode == OpenMode::HeldThumbnails {
            return self
                .point_thumbnail(self.thumbnail_focus)
                .map_or(Hit::Center, Hit::Item);
        }
        if self.waiting_first_move() {
            return Hit::Center;
        }
        self.delta()
            .map(|(x, y)| hit(&layout(self.items().len(), 1.0), x, y))
            .unwrap_or(Hit::Center)
    }
    /// Ponteiro sobre o botão de voltar: só num submenu e só no círculo central de fato
    /// (não vale o centro "falso" de `waiting_first_move`, que pode estar sobre uma fatia).
    fn back_hovered(&self) -> bool {
        !self.path.is_empty()
            && self
                .delta()
                .is_some_and(|(x, y)| hit(&layout(self.items().len(), 1.0), x, y) == Hit::Center)
    }
    /// O que o desenho mostra como realçado: muda quando é preciso redesenhar.
    fn hover(&self) -> (Hit, bool) {
        (self.selection(), self.back_hovered())
    }
    /// Registra o piscar de confirmação se `path` estiver no nível visível agora.
    fn trigger_pulse(&mut self, path: &[usize], now: Instant) {
        if path.len() == self.path.len() + 1 && path[..self.path.len()] == self.path[..] {
            self.pulse = Some((self.path.clone(), path[self.path.len()], now));
        }
    }
    /// Pulso ativo no nível visível (`Some((índice, ms))`), ou `None` se já acabou.
    fn active_pulse(&self, now: Instant, duration_ms: f32) -> Option<(usize, f32)> {
        if !duration_ms.is_finite() || duration_ms <= 0.0 {
            return None;
        }
        let (level, idx, since) = self.pulse.as_ref()?;
        if level != &self.path {
            return None;
        }
        let ms = now.saturating_duration_since(*since).as_secs_f32() * 1000.0;
        (ms < duration_ms).then_some((*idx, ms))
    }
    /// Volta ao nível anterior. O menu pai reaparece no mesmo centro (só se ajusta à tela) e
    /// com a animação de abrir. No menu raiz não há para onde voltar.
    fn back(&mut self) -> Decision {
        if self.path.is_empty() {
            return Decision::None;
        }
        self.level_change = Some(self.level_from(Instant::now()));
        self.path.pop();
        self.pulse = None;
        self.wheel_accum = 0.0;
        if let Some(c) = self.center {
            self.place(c);
        }
        self.animation = animation_start(Instant::now());
        Decision::Changed
    }
    fn choose(&mut self, index: usize) -> Decision {
        let Some(item) = self.items().get(index) else {
            return Decision::Cancelled;
        };
        let submenu = item.is_submenu();
        let stays_open = item.stays_open_in_menu();
        if submenu {
            self.level_change = Some(self.level_from(Instant::now()));
            self.pulse = None;
            self.wheel_accum = 0.0;
            self.path.push(index);
            if let Some(p) = self.cursor {
                self.place(p);
            }
            self.animation = animation_start(Instant::now());
            self.mode = OpenMode::Click;
            Decision::Changed
        } else if stays_open {
            let mut path = self.path.clone();
            path.push(index);
            if self.mode == OpenMode::HeldButton {
                self.triggered_while_held = true;
            }
            self.trigger_pulse(&path, Instant::now());
            Decision::Triggered { path, action: None }
        } else {
            self.path.push(index);
            Decision::Selected(self.path.clone())
        }
    }
    /// Tecla apertada com o menu aberto: Esc cancela; uma tecla de item escolhe o item em
    /// qualquer gaveta do menu deste botão sem precisar abri-la.
    fn key_press(&mut self, key: MenuKey) -> Decision {
        match key {
            MenuKey::Escape => Decision::Cancelled,
            MenuKey::Item(k) => {
                let Some(path) = self.menu.find_by_key(&k) else {
                    return Decision::None;
                };
                let Some(item) = self.menu.item_at(&path) else {
                    return Decision::None;
                };
                if item.is_submenu() {
                    self.level_change = Some(self.level_from(Instant::now()));
                    self.path = path;
                    self.pulse = None;
                    self.wheel_accum = 0.0;
                    if let Some(p) = self.cursor {
                        self.place(p);
                    }
                    self.animation = animation_start(Instant::now());
                    self.mode = OpenMode::Click;
                    Decision::Changed
                } else if item.stays_open_in_menu() {
                    if self.mode == OpenMode::HeldButton {
                        self.triggered_while_held = true;
                    }
                    self.trigger_pulse(&path, Instant::now());
                    Decision::Triggered { path, action: None }
                } else {
                    Decision::Selected(path)
                }
            }
        }
    }
    /// Roda do mouse sobre um item de volume: girar para cima (`discrete < 0` ou `absolute < 0`)
    /// aumenta; girar para baixo diminui, mantendo o menu aberto e piscando o item.
    fn wheel(&mut self, discrete: i32, absolute: f64) -> Decision {
        self.mru_release_target = None;
        if self.mode == OpenMode::HeldThumbnails {
            if self.center.is_none() || self.thumbnail_pages() <= 1 {
                return Decision::None;
            }
            let step = self.wheel_step(discrete, absolute);
            let page = self
                .thumbnail_page
                .saturating_add_signed(step as isize)
                .min(self.thumbnail_pages() - 1);
            if page == self.thumbnail_page {
                return Decision::None;
            }
            self.thumbnail_page = page;
            self.thumbnail_focus = self.point_thumbnail(None);
            return Decision::Changed;
        }
        if self.center.is_none() {
            return Decision::None;
        }
        let Hit::Item(index) = self.selection() else {
            self.wheel_accum = 0.0;
            return Decision::None;
        };
        if !self
            .items()
            .get(index)
            .is_some_and(MenuItem::stays_open_in_menu)
        {
            self.wheel_accum = 0.0;
            return Decision::None;
        }
        let step = self.wheel_step(discrete, absolute);
        if step == 0 {
            return Decision::None;
        }
        let op = if step < 0 {
            MediaOp::VolumeUp
        } else {
            MediaOp::VolumeDown
        };
        let mut path = self.path.clone();
        path.push(index);
        if self.mode == OpenMode::HeldButton {
            self.triggered_while_held = true;
        }
        self.trigger_pulse(&path, Instant::now());
        Decision::Triggered {
            path,
            action: Some(Action::Media { op }),
        }
    }
    fn wheel_step(&mut self, discrete: i32, absolute: f64) -> i32 {
        if discrete != 0 {
            self.wheel_accum = 0.0;
            discrete.signum()
        } else {
            self.wheel_accum += absolute;
            if self.wheel_accum <= -15.0 {
                self.wheel_accum += 15.0;
                -1
            } else if self.wheel_accum >= 15.0 {
                self.wheel_accum -= 15.0;
                1
            } else {
                0
            }
        }
    }
    /// Movimento do ponteiro. Em [`OpenMode::HeldPushOut`], empurrar além do raio externo do
    /// anel sobre uma gaveta abre a segunda roda centrada no cursor, mantendo o botão segurado.
    fn motion(&mut self, p: (f64, f64)) -> Decision {
        if self.pad {
            // No menu do controle, quem aponta é o analógico: um esbarrão no mouse não pode
            // desfazer a mira (o `Aim` só é reenviado quando a direção muda).
            return Decision::None;
        }
        let old = self.hover();
        self.cursor = Some(p);
        if self.mru_release_target.is_some()
            && self
                .anchor
                .is_some_and(|a| (p.0 - a.0).hypot(p.1 - a.1) >= SHIFT_SLOP)
        {
            self.mru_release_target = None;
        }
        if self.mode == OpenMode::HeldThumbnails {
            if !self.waiting_first_move() {
                self.anchor = None;
            }
            self.thumbnail_focus = self.point_thumbnail(self.thumbnail_focus);
        }
        if self.mode == OpenMode::HeldPushOut
            && !self.waiting_first_move()
            && let Some((dx, dy)) = self.delta()
        {
            let geom = layout(self.items().len(), 1.0);
            if dx.hypot(dy) > geom.outer_radius
                && let Hit::Item(index) = hit(&geom, dx, dy)
                && self.items().get(index).is_some_and(MenuItem::is_submenu)
            {
                self.level_change = Some(self.level_from(Instant::now()));
                self.pulse = None;
                self.wheel_accum = 0.0;
                self.path.push(index);
                self.place(p);
                self.animation = animation_start(Instant::now());
                return Decision::Changed;
            }
        }
        if self.hover() != old {
            Decision::Changed
        } else {
            Decision::None
        }
    }
    /// Direção do controle: leva o "cursor" virtual para o lado apontado e só destaca. Quem
    /// ativa é o `A` ([`Session::pad_confirm`]), um atalho ou o analógico direito (depois de a
    /// fatia se firmar, ver [`Session::pad_right`]). `(0, 0)` volta ao centro.
    fn pad_aim(&mut self, x: f32, y: f32, source: AimSource) -> Decision {
        self.pad_source = source;
        let Some(center) = self.center else {
            self.pad_push(PadCmd::Aim(x, y, source));
            return Decision::None;
        };
        if self.mode == OpenMode::HeldThumbnails {
            return self.pad_thumb_aim(x, y, source, center);
        }
        let old = self.hover();
        // O centro pode ter sido deslocado da borda: sem isso, "esperando o primeiro movimento"
        // esconderia a direção.
        self.anchor = Some(center);
        let magnitude = x.hypot(y);
        if magnitude <= f32::EPSILON {
            self.cursor = Some(center);
        } else {
            // Só a direção importa: o cursor fica no meio do anel, na fatia apontada.
            let reach = self.pad_reach();
            self.cursor = Some((
                center.0 + f64::from(x / magnitude * reach),
                center.1 + f64::from(y / magnitude * reach),
            ));
        }
        if self.hover() != old {
            Decision::Changed
        } else {
            Decision::None
        }
    }
    /// Miniaturas pelo controle. Os dois analógicos destacam o cartão que está naquela direção a
    /// partir do centro da tela (o direito ainda ativa, ver `PadEvent::Right`; o esquerdo espera
    /// o `A`); o D-pad anda um cartão por empurrão.
    fn pad_thumb_aim(&mut self, x: f32, y: f32, source: AimSource, center: (f64, f64)) -> Decision {
        self.anchor = Some(center);
        let moving = x.hypot(y) > f32::EPSILON;
        let target = if !moving {
            self.pad_neutral = true;
            None
        } else if source != AimSource::Dpad {
            self.thumb_by_direction(x, y)
        } else if std::mem::take(&mut self.pad_neutral) {
            let step = self.thumb_step(x, y);
            if step.is_none() && self.thumbnail_focus.is_some() {
                // Passou da última (ou da primeira) linha: troca de página.
                let forward = if x.abs() >= y.abs() { x > 0.0 } else { y > 0.0 };
                return self.pad_thumb_page(if forward { 1 } else { -1 }, true);
            }
            step
        } else {
            None
        };
        let Some(index) = target else {
            return Decision::None;
        };
        let Some(layout) = self.thumbnail_layout() else {
            return Decision::None;
        };
        let (cx, cy) = layout.center(index);
        self.cursor = Some((f64::from(cx), f64::from(cy)));
        if self.thumbnail_focus == Some(index) {
            Decision::None
        } else {
            self.thumbnail_focus = Some(index);
            Decision::Changed
        }
    }

    /// Troca a página das miniaturas pelo controle. Com `from_edge` (empurrou além da borda da
    /// grade) o destaque cai no primeiro cartão ao avançar e no último ao voltar; com LB/RB, no
    /// primeiro. Sem página nessa direção, nada muda.
    fn pad_thumb_page(&mut self, delta: isize, from_edge: bool) -> Decision {
        let page = self
            .thumbnail_page
            .saturating_add_signed(delta)
            .min(self.thumbnail_pages().saturating_sub(1));
        if page == self.thumbnail_page {
            return Decision::None;
        }
        self.thumbnail_page = page;
        let count = self.items().len();
        let focus = if from_edge && delta < 0 {
            count.checked_sub(1)
        } else {
            (count > 0).then_some(0)
        };
        self.thumbnail_focus = focus;
        self.cursor = focus.and_then(|i| {
            let (cx, cy) = self.thumbnail_layout()?.center(i);
            Some((f64::from(cx), f64::from(cy)))
        });
        Decision::Changed
    }

    /// Cartão da página mais alinhado com a direção `(x, y)` a partir do centro da tela.
    fn thumb_by_direction(&self, x: f32, y: f32) -> Option<usize> {
        let layout = self.thumbnail_layout()?;
        let (w, h) = self.bounds?;
        let origin = (w as f32 / 2.0, h as f32 / 2.0);
        let magnitude = x.hypot(y);
        (0..self.items().len())
            .map(|i| {
                let (cx, cy) = layout.center(i);
                let (vx, vy) = (cx - origin.0, cy - origin.1);
                let distance = vx.hypot(vy);
                // Um cartão no centro não tem direção: só vale se for o único.
                let cos = if distance < 1.0 {
                    0.0
                } else {
                    (vx * x + vy * y) / (distance * magnitude)
                };
                (i, cos, distance)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
            .map(|(i, ..)| i)
    }

    /// Um passo na grade, no eixo dominante de `(dx, dy)`. Sem cartão destacado, o primeiro
    /// passo vai ao cartão mais perto do centro da tela.
    fn thumb_step(&self, dx: f32, dy: f32) -> Option<usize> {
        let layout = self.thumbnail_layout()?;
        let count = self.items().len();
        let (w, h) = self.bounds?;
        let screen = (w as f32 / 2.0, h as f32 / 2.0);
        let current = self.thumbnail_focus.filter(|&i| i < count);
        let Some(current) = current else {
            return (0..count).min_by(|&a, &b| {
                let da = layout.center(a);
                let db = layout.center(b);
                (da.0 - screen.0)
                    .hypot(da.1 - screen.1)
                    .total_cmp(&(db.0 - screen.0).hypot(db.1 - screen.1))
            });
        };
        let (ox, oy) = layout.center(current);
        let (ux, uy) = if dx.abs() >= dy.abs() {
            (dx.signum(), 0.0)
        } else {
            (0.0, dy.signum())
        };
        (0..count)
            .filter(|&i| i != current)
            .filter_map(|i| {
                let (cx, cy) = layout.center(i);
                let (vx, vy) = (cx - ox, cy - oy);
                let along = vx * ux + vy * uy;
                let across = (vx * uy - vy * ux).abs();
                (along > 1.0).then_some((i, along + 2.0 * across))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Distância do centro, no meio do anel, em que o cursor do controle fica.
    fn pad_reach(&self) -> f32 {
        let geom = layout(self.items().len(), 1.0);
        0.5 * (geom.inner_radius + geom.outer_radius)
    }
    /// Guarda um comando que chegou antes de o menu ter centro. Miras seguidas viram uma só (só
    /// a última importa); o resto fica na ordem em que chegou.
    fn pad_push(&mut self, cmd: PadCmd) {
        if let (PadCmd::Aim(..), Some(last @ PadCmd::Aim(..))) = (&cmd, self.pad_queue.last_mut()) {
            *last = cmd;
        } else if self.pad_queue.len() < PAD_QUEUE_MAX {
            self.pad_queue.push(cmd);
        }
    }
    /// Fatia (índice do item do nível atual) que a direção `(x, y)` aponta, sem depender do
    /// centro do menu.
    fn pad_slice(&self, x: f32, y: f32) -> Option<usize> {
        let magnitude = x.hypot(y);
        if magnitude <= f32::EPSILON {
            return None;
        }
        if self.mode == OpenMode::HeldThumbnails {
            return self.thumb_by_direction(x, y);
        }
        let geom = layout(self.items().len(), 1.0);
        let reach = self.pad_reach();
        match hit(&geom, x / magnitude * reach, y / magnitude * reach) {
            Hit::Item(i) => Some(i),
            _ => None,
        }
    }
    /// Analógico direito sozinho (zona morta própria). Zero rearma. Fora dela, a mesma fatia por
    /// [`PAD_STABLE_FOR`] vira uma ativação ([`Session::pad_tick`]): os eixos X e Y chegam em
    /// eventos separados, então a primeira leitura (só X) ainda não é a direção final.
    fn pad_right(&mut self, x: f32, y: f32, now: Instant) {
        self.pad_mag = x.hypot(y);
        if x == 0.0 && y == 0.0 {
            self.pad_armed = true;
            self.pad_stable = None;
            return;
        }
        if !self.pad_armed {
            return;
        }
        match self.pad_slice(x, y) {
            Some(slice) if self.pad_stable.is_none_or(|(s, _)| s != slice) => {
                self.pad_stable = Some((slice, now));
            }
            Some(_) => {}
            None => self.pad_stable = None,
        }
    }
    /// Quando o analógico direito, se continuar na mesma fatia, ativa o item.
    fn pad_deadline(&self) -> Option<Instant> {
        self.pad_stable.map(|(_, since)| since + self.pad_settle())
    }
    /// Seletor radial na raiz com o analógico direito ainda a meio curso: espera mais, para o
    /// "empurrar até o fim" (abrir as janelas do app) poder acontecer.
    fn pad_partial(&self) -> bool {
        self.mode == OpenMode::HeldPushOut && self.path.is_empty() && self.pad_mag < PAD_PUSH_OUT
    }
    fn pad_settle(&self) -> Duration {
        if self.pad_partial() {
            PAD_PARTIAL_SETTLE
        } else {
            PAD_STABLE_FOR
        }
    }
    /// Passa o tempo: a fatia do analógico direito firmou, ativa o item (uma gaveta abre) e só
    /// rearma quando o analógico voltar ao centro.
    fn pad_tick(&mut self, now: Instant) -> Decision {
        let Some((_, since)) = self.pad_stable else {
            return Decision::None;
        };
        if now < since + self.pad_settle() {
            return Decision::None;
        }
        self.pad_stable = None;
        // Outro controle assumiu a mira (esquerdo, D-pad): o direito não ativa nada.
        if !self.pad_armed || self.pad_source != AimSource::Right {
            return Decision::None;
        }
        self.pad_armed = false;
        // Seletor radial: a meio curso o app é escolhido (a janela mais recente dele); só o
        // curso todo abre as janelas.
        if self.pad_partial()
            && let Hit::Item(i) = self.selection()
            && self.items().get(i).is_some_and(|item| {
                item.is_submenu() && !toolbox_core::window_switcher::is_more_drawer(item)
            })
        {
            return self.most_recent_window(i);
        }
        self.pad_confirm()
    }
    /// Abre a gaveta `index` e leva o "cursor" de volta ao centro dela.
    fn pad_enter_drawer(&mut self, index: usize, center: (f64, f64)) -> Decision {
        let mut path = self.path.clone();
        path.push(index);
        self.pad_open_path(path, center)
    }
    /// Vai para a gaveta em `path` (de qualquer nível) e leva o "cursor" ao centro dela.
    fn pad_open_path(&mut self, path: Vec<usize>, center: (f64, f64)) -> Decision {
        self.level_change = Some(self.level_from(Instant::now()));
        self.pulse = None;
        self.wheel_accum = 0.0;
        self.pad_stable = None;
        self.path = path;
        self.place(center);
        self.cursor = self.center;
        self.anchor = self.center;
        self.animation = animation_start(Instant::now());
        Decision::Changed
    }
    /// Gatilho solto, pela seleção real do menu: sem nada destacado cancela; com um item
    /// destacado o menu fica aberto (esquerdo e D-pad esperam o `A`; o direito, a estabilização
    /// que já está contando). Com `stay_open`, soltar nunca fecha nem ativa.
    fn pad_release(&mut self, stay_open: bool) -> Decision {
        if self.center.is_none() {
            self.pad_push(PadCmd::Release(stay_open));
            return Decision::None;
        }
        if stay_open {
            return Decision::None;
        }
        match self.selection() {
            Hit::Item(_) => Decision::None,
            _ => Decision::Cancelled,
        }
    }
    /// `A`: o item apontado; sem item, não faz nada.
    fn pad_confirm(&mut self) -> Decision {
        if self.center.is_none() {
            self.pad_push(PadCmd::Confirm);
            return Decision::None;
        }
        match self.selection() {
            Hit::Item(i) => self.pad_choose(i),
            _ => Decision::None,
        }
    }
    fn pad_choose(&mut self, index: usize) -> Decision {
        if self.mode == OpenMode::HeldThumbnails {
            // O índice da grade é da página; o desfecho usa o global.
            return Decision::Selected(vec![self.thumbnail_page * THUMBNAILS_PER_PAGE + index]);
        }
        if self.items().get(index).is_some_and(MenuItem::is_submenu)
            && let Some(center) = self.center
        {
            return self.pad_enter_drawer(index, center);
        }
        self.choose(index)
    }
    /// Botão de atalho: vale para o menu inteiro. Um item de ação roda onde quer que esteja; uma
    /// gaveta é aberta (navegando até ela, se o menu estiver em outra).
    fn pad_shortcut(&mut self, code: u16) -> Decision {
        let Some(center) = self.center else {
            self.pad_push(PadCmd::Shortcut(code));
            return Decision::None;
        };
        // No seletor, o botão de fechar (o X, ou o Y se o X abre um gesto) fecha a janela em foco.
        if self.is_switcher() && Some(code) == self.pad_close {
            return self.close_window();
        }
        // Miniaturas: LB e RB trocam de página (no seletor não há atalho de item).
        if self.mode == OpenMode::HeldThumbnails {
            return match code {
                0x136 => self.pad_thumb_page(-1, false),
                0x137 => self.pad_thumb_page(1, false),
                _ => Decision::None,
            };
        }
        let Some(mut target) = self.menu.find_by_pad_button(code) else {
            return Decision::None;
        };
        let Some(index) = target.pop() else {
            return Decision::None;
        };
        if self
            .items_at(&target)
            .get(index)
            .is_some_and(MenuItem::is_submenu)
        {
            target.push(index);
            return self.pad_open_path(target, center);
        }
        // Item de ação: `choose` usa o caminho atual como base. Um item que mantém o menu
        // aberto não pode deixar o menu em outra gaveta.
        let previous = std::mem::replace(&mut self.path, target);
        let decision = self.choose(index);
        if !matches!(decision, Decision::Selected(_)) {
            self.path = previous;
        }
        decision
    }
    /// O menu ganhou centro: repete, na ordem, o que o controle mandou antes. Para no primeiro
    /// desfecho que fecha o menu.
    fn pad_replay(&mut self) -> Decision {
        let mut result = Decision::Changed;
        for cmd in std::mem::take(&mut self.pad_queue) {
            let decision = match cmd {
                PadCmd::Aim(x, y, source) => self.pad_aim(x, y, source),
                PadCmd::Confirm => self.pad_confirm(),
                PadCmd::Shortcut(code) => self.pad_shortcut(code),
                PadCmd::Release(stay_open) => self.pad_release(stay_open),
            };
            match decision {
                Decision::None | Decision::Changed => {}
                other => {
                    result = other;
                    break;
                }
            }
        }
        result
    }
    /// `B`: volta uma gaveta; no menu raiz, cancela. No seletor de janelas, sai sem escolher.
    fn pad_cancel(&mut self) -> Decision {
        if self.path.is_empty() || self.is_switcher() {
            Decision::Cancelled
        } else {
            self.back()
        }
    }
    /// Seletor de janelas (radial "Apps e janelas" ou miniaturas).
    fn is_switcher(&self) -> bool {
        matches!(self.mode, OpenMode::HeldPushOut | OpenMode::HeldThumbnails)
    }
    /// Caminho da janela apontada (cartão em foco ou item de janela destacado), se houver.
    fn close_target(&self) -> Option<Vec<usize>> {
        let Hit::Item(index) = self.selection() else {
            return None;
        };
        let path = if self.mode == OpenMode::HeldThumbnails {
            vec![self.thumbnail_page * THUMBNAILS_PER_PAGE + index]
        } else {
            let mut path = self.path.clone();
            path.push(index);
            path
        };
        matches!(
            self.menu
                .item_at(&path)
                .and_then(|item| item.action.as_ref()),
            Some(Action::FocusWindow { .. })
        )
        .then_some(path)
    }
    /// Pede para fechar a janela apontada; sem uma, nada. A soltura sem movimento deixa de
    /// valer: a "janela anterior" pode ser justamente a que fecha.
    fn close_window(&mut self) -> Decision {
        if self
            .close_blocked_until
            .is_some_and(|until| Instant::now() < until)
        {
            return Decision::None;
        }
        match self.close_target() {
            Some(path) => {
                self.mru_release_target = None;
                Decision::CloseWindow(path)
            }
            None => Decision::None,
        }
    }
    /// Troca a lista do seletor aberto (uma janela fechou) sem fechá-lo. A gaveta aberta fica
    /// se ainda existir, achada pelas janelas dela, não pelo índice ([`same_drawer_path`]); nas
    /// miniaturas, a página e o foco ficam no mesmo lugar, ou no último
    /// que restou. Lista vazia não é aceita (`false`): quem chama fecha o seletor.
    fn replace_menu(&mut self, menu: Menu) -> bool {
        if menu.items.is_empty() {
            return false;
        }
        let old = std::mem::replace(&mut self.menu, menu);
        let path = same_drawer_path(&old, &self.menu, &self.path);
        self.close_blocked_until = Some(Instant::now() + CLOSE_GRACE);
        if path != self.path {
            self.level_change = Some(self.level_from(Instant::now()));
            self.path = path;
            if let Some(c) = self.center {
                self.place(c);
            }
            self.animation = animation_start(Instant::now());
        }
        let last_page = self.thumbnail_pages().saturating_sub(1);
        if self.thumbnail_page > last_page {
            self.thumbnail_page = last_page;
            // A página sumiu: o foco vai para o último cartão da anterior.
            self.thumbnail_focus = self.thumbnail_focus.map(|_| usize::MAX);
        }
        let on_page = self.items().len();
        self.thumbnail_focus = self
            .thumbnail_focus
            .map(|f| f.min(on_page.saturating_sub(1)));
        if self.pad && self.mode == OpenMode::HeldThumbnails {
            // O controle aponta pelo centro do cartão em foco, e a grade mudou.
            self.cursor = self.thumbnail_focus.and_then(|i| {
                let (cx, cy) = self.thumbnail_layout()?.center(i);
                Some((f64::from(cx), f64::from(cy)))
            });
        }
        self.mru_release_target = None;
        self.glyphs.clear();
        self.glyph_sizes.clear();
        self.focused = None;
        self.pulse = None;
        self.pad_stable = None;
        true
    }
    fn release(&mut self) -> Decision {
        if self.mode == OpenMode::Click {
            return Decision::None;
        }
        if self.center.is_none() {
            self.pending_release = true;
            return Decision::None;
        }
        if let Some(path) = self.mru_release_target.take() {
            return Decision::Selected(path);
        }
        if self.mode == OpenMode::HeldThumbnails {
            return match self.selection() {
                Hit::Item(index) => {
                    Decision::Selected(vec![self.thumbnail_page * THUMBNAILS_PER_PAGE + index])
                }
                _ => Decision::Cancelled,
            };
        }
        if self.triggered_while_held {
            return Decision::Cancelled;
        }
        // Sem cursor (ponteiro saiu da surface) `selection` vira Center.
        match self.selection() {
            Hit::Item(i)
                if self
                    .items()
                    .get(i)
                    .is_some_and(MenuItem::stays_open_in_menu) =>
            {
                self.path.push(i);
                Decision::Selected(self.path.clone())
            }
            Hit::Item(i)
                if self.mode == OpenMode::HeldPushOut
                    && self.items().get(i).is_some_and(|item| {
                        item.is_submenu() && !toolbox_core::window_switcher::is_more_drawer(item)
                    }) =>
            {
                // Soltar dentro do anel num app com várias janelas foca a janela mais recente
                // dele (primeira folha da gaveta, como no protótipo).
                self.most_recent_window(i)
            }
            Hit::Item(i) => self.choose(i),
            _ if self.mode == OpenMode::HeldPushOut => Decision::Cancelled,
            _ => {
                self.mode = OpenMode::Click;
                Decision::Changed
            }
        }
    }
    /// A janela mais recente do app `index` (primeira folha da gaveta dele).
    fn most_recent_window(&mut self, index: usize) -> Decision {
        self.path.push(index);
        while self.items().first().is_some_and(MenuItem::is_submenu) {
            self.path.push(0);
        }
        if self.items().is_empty() {
            Decision::Cancelled
        } else {
            self.path.push(0);
            Decision::Selected(self.path.clone())
        }
    }
    fn click(&mut self, button: u32) -> Decision {
        if button == 0x111 {
            // No seletor de janelas, o botão direito fecha a janela apontada (fora de um cartão
            // ou item de janela, nada); nos outros menus, cancela.
            if self.is_switcher() {
                return self.close_window();
            }
            return Decision::Cancelled;
        }
        if button != 0x110 {
            return Decision::None;
        }
        if self.mode != OpenMode::Click {
            if let Hit::Item(i) = self.selection()
                && self
                    .items()
                    .get(i)
                    .is_some_and(MenuItem::stays_open_in_menu)
            {
                return self.choose(i);
            }
            // Nunca fica preso esperando o LongEnd: o clique esquerdo solta o menu.
            self.mru_release_target = None;
            return self.release();
        }
        let Some((x, y)) = self.delta() else {
            return Decision::None;
        };
        if x.hypot(y) > layout(self.items().len(), 1.0).outer_radius {
            return Decision::Cancelled;
        }
        if self.back_hovered() {
            return self.back();
        }
        match self.selection() {
            Hit::Item(i) => self.choose(i),
            _ => Decision::Cancelled,
        }
    }
    fn leave(&mut self) -> Decision {
        let old = self.hover();
        self.cursor = None;
        self.thumbnail_focus = None;
        self.mru_release_target = None;
        if self.hover() != old {
            Decision::Changed
        } else {
            Decision::None
        }
    }
    fn enter(&mut self, p: (f64, f64)) -> Decision {
        let p = match self.bounds {
            Some((w, h)) if self.screen_center => (w / 2.0, h / 2.0),
            _ => p,
        };
        if self.center.is_none() {
            self.place(p);
            self.animation = animation_start(Instant::now());
        }
        self.cursor = Some(p);
        if self.pad && self.mode == OpenMode::HeldThumbnails {
            // Nada destacado até o controle apontar: o centro da tela pode cair sobre um cartão.
            self.cursor = None;
        }
        if self.pad {
            // O que o controle mandou antes do centro (mira, `A`, atalho, soltura) vale agora,
            // na ordem em que chegou.
            return self.pad_replay();
        }
        if self.pending_release {
            self.pending_release = false;
            self.release()
        } else {
            Decision::Changed
        }
    }
}
/// Retângulo em pixels de buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Rect {
    fn union(self, other: Rect) -> Rect {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = (self.x + self.w).max(other.x + other.w);
        let y1 = (self.y + self.h).max(other.y + other.h);
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
    /// Interseção com um buffer `w`×`h`; `None` se ficar vazia.
    fn clip(self, w: i32, h: i32) -> Option<Rect> {
        let x0 = self.x.max(0);
        let y0 = self.y.max(0);
        let x1 = (self.x + self.w).min(w);
        let y1 = (self.y + self.h).min(h);
        (x1 > x0 && y1 > y0).then_some(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }
}
/// Zera só as linhas do retângulo (buffer ARGB de `w` pixels por linha).
fn clear_rect(canvas: &mut [u8], w: i32, rect: Rect) {
    for y in rect.y..rect.y + rect.h {
        let start = ((y * w + rect.x) * 4) as usize;
        let end = start + rect.w as usize * 4;
        if let Some(row) = canvas.get_mut(start..end) {
            row.fill(0);
        }
    }
}
/// Copia a parte visível (`rect`) do tile RGBA pré-multiplicado, com origem em
/// `(ox, oy)` no buffer, para o canvas ARGB8888 (BGRA em memória).
fn blit_tile(tile: &[u8], side: i32, origin: (i32, i32), canvas: &mut [u8], w: i32, rect: Rect) {
    for y in rect.y..rect.y + rect.h {
        let src = (((y - origin.1) * side + (rect.x - origin.0)) * 4) as usize;
        let dst = ((y * w + rect.x) * 4) as usize;
        let n = rect.w as usize * 4;
        let (Some(from), Some(to)) = (tile.get(src..src + n), canvas.get_mut(dst..dst + n)) else {
            continue;
        };
        let (to, _) = to.as_chunks_mut::<4>();
        let (from, _) = from.as_chunks::<4>();
        for (d, s) in to.iter_mut().zip(from) {
            *d = [s[2], s[1], s[0], s[3]];
        }
    }
}
/// Como [`blit_tile`], mas compondo por cima do que já está no canvas (fonte sobre destino,
/// ambos pré-multiplicados): a caixa de descrição pode cobrir a borda do menu.
fn blit_over(tile: &[u8], width: i32, origin: (i32, i32), canvas: &mut [u8], w: i32, rect: Rect) {
    for y in rect.y..rect.y + rect.h {
        let src = (((y - origin.1) * width + (rect.x - origin.0)) * 4) as usize;
        let dst = ((y * w + rect.x) * 4) as usize;
        let n = rect.w as usize * 4;
        let (Some(from), Some(to)) = (tile.get(src..src + n), canvas.get_mut(dst..dst + n)) else {
            continue;
        };
        let (to, _) = to.as_chunks_mut::<4>();
        let (from, _) = from.as_chunks::<4>();
        for (d, s) in to.iter_mut().zip(from) {
            let keep = 255 - u16::from(s[3]);
            let over =
                |src: u8, dst: u8| src.saturating_add(((u16::from(dst) * keep + 127) / 255) as u8);
            *d = [
                over(s[2], d[0]),
                over(s[1], d[1]),
                over(s[0], d[2]),
                over(s[3], d[3]),
            ];
        }
    }
}
/// Milissegundos até o prazo (arredondados para cima); -1 sem prazo pendente.
fn poll_timeout_ms(deadline: Option<Instant>, now: Instant) -> i32 {
    deadline.map_or(-1, |d| {
        d.saturating_duration_since(now)
            .as_micros()
            .div_ceil(1000)
            .min(i32::MAX as u128) as i32
    })
}
/// Sem `wl_pointer.enter` neste prazo após o último configure, a abertura é cancelada.
const ENTER_DEADLINE: Duration = Duration::from_millis(300);
/// Prazo antes do primeiro configure (compositor ocupado).
const CONFIGURE_DEADLINE: Duration = Duration::from_millis(1000);

/// O prazo do `enter` só cancela enquanto nenhuma surface recebeu o ponteiro (sem centro).
fn enter_timed_out(deadline: Option<Instant>, entered: bool, now: Instant) -> bool {
    !entered && deadline.is_some_and(|d| now >= d)
}

/// Prazo do `enter` que o laço pode entregar ao `poll(2)`: só existe enquanto o ponteiro não
/// entrou. Com o ponteiro dentro, um prazo vencido faria `poll_timeout_ms` devolver 0 em laço
/// (100% de CPU) sem nada que o cancelasse.
fn pending_enter_deadline(deadline: Option<Instant>, entered: bool) -> Option<Instant> {
    if entered { None } else { deadline }
}

struct Buf {
    buffer: Buffer,
    /// Último retângulo desenhado neste buffer (a limpar antes de redesenhar).
    last: Option<Rect>,
}
/// Uma surface layer-shell numa saída, com seus buffers.
struct Surf {
    layer: LayerSurface,
    /// Saída pedida na criação (`None` = o compositor escolhe).
    output: Option<wl_output::WlOutput>,
    fs: Option<fscale::WpFractionalScaleV1>,
    viewport: Option<wp_viewport::WpViewport>,
    pool: Option<SlotPool>,
    bufs: Vec<Buf>,
    buf_dims: (i32, i32, wl_shm::Format),
    cur: usize,
    width: u32,
    height: u32,
    scale120: u32,
    configured: bool,
    frame_pending: bool,
    dirty: bool,
    /// Área não transparente do último quadro enviado ao compositor.
    committed: Option<Rect>,
    /// Buffers recém-criados: o próximo quadro declara damage total uma vez.
    need_full: bool,
}
impl Surf {
    fn new(
        layer: LayerSurface,
        output: Option<wl_output::WlOutput>,
        app: &App,
        qh: &QueueHandle<App>,
    ) -> Self {
        let s = layer.wl_surface();
        Surf {
            fs: app.fm.as_ref().map(|m| m.get_fractional_scale(s, qh, ())),
            viewport: app.vm.as_ref().map(|m| m.get_viewport(s, qh, ())),
            layer,
            output,
            pool: None,
            bufs: Vec::new(),
            buf_dims: (0, 0, wl_shm::Format::Argb8888),
            cur: 0,
            width: 0,
            height: 0,
            scale120: 120,
            configured: false,
            frame_pending: false,
            dirty: false,
            committed: None,
            need_full: false,
        }
    }
    /// Escala do buffer: fracionária com viewport, inteira (para cima) sem ele.
    fn scale(&self) -> f32 {
        if self.viewport.is_some() {
            self.scale120 as f32 / 120.0
        } else {
            self.scale120.div_ceil(120) as f32
        }
    }
    fn destroy(mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        if let Some(f) = self.fs.take() {
            f.destroy();
        }
    }
    /// Garante `count` buffers `w`×`h` num pool novo (memória sempre zerada).
    fn ensure_buffers(&mut self, shm: &Shm, w: i32, h: i32, count: usize) -> io::Result<()> {
        self.ensure_buffers_with_format(shm, w, h, count, wl_shm::Format::Argb8888)
    }

    fn ensure_buffers_with_format(
        &mut self,
        shm: &Shm,
        w: i32,
        h: i32,
        count: usize,
        format: wl_shm::Format,
    ) -> io::Result<()> {
        if self.buf_dims == (w, h, format) && self.bufs.len() == count {
            return Ok(());
        }
        self.bufs.clear();
        self.pool = None;
        let stride = w * 4;
        let mut pool =
            SlotPool::new(stride as usize * h as usize * count, shm).map_err(io_error)?;
        for _ in 0..count {
            let (buffer, _) = pool.create_buffer(w, h, stride, format).map_err(io_error)?;
            self.bufs.push(Buf { buffer, last: None });
        }
        self.pool = Some(pool);
        self.buf_dims = (w, h, format);
        self.cur = 0;
        self.committed = None;
        self.need_full = true;
        Ok(())
    }
}
/// A surface pequena da pílula e o que ela mostra.
struct PillSurf {
    id: u64,
    surf: Surf,
    label: Cow<'static, str>,
    /// Aviso: quadro parado, sem arco.
    notice: bool,
    /// Aviso informativo (azul) em vez de falha (âmbar).
    info: bool,
    /// Amostra de cor do conta-gotas.
    swatch: Option<[u8; 3]>,
    /// Gravação: barras pelo nível do microfone, com animação como fallback.
    recording: bool,
    level: Option<mic_level::Level>,
    started: Instant,
    /// Tema em que a pílula é desenhada.
    theme: Option<String>,
    /// Pílula clicável: parada, com o "×".
    clickable: bool,
}
/// Caixa de descrição já rasterizada, com o que a define.
struct DescriptionTile {
    text: String,
    scale: f32,
    /// Tema do nível em que ela foi desenhada.
    theme: String,
    /// Tamanho lógico (escala 1).
    size: (u32, u32),
    pixmap: tiny_skia::Pixmap,
}
/// Caixa de texto (a da descrição) com `text` no tema `theme` e na escala `scale`. `None` sem
/// texto ou se o pixmap não puder ser alocado.
fn text_tile(skins: &mut Skins, text: &str, theme: &str, scale: f32) -> Option<DescriptionTile> {
    let skin = skins.skin(Some(theme));
    let size = skin.description_size(text);
    if size.0 == 0 || size.1 == 0 {
        return None;
    }
    let mut pixmap = tiny_skia::Pixmap::new(
        (size.0 as f32 * scale).ceil() as u32,
        (size.1 as f32 * scale).ceil() as u32,
    )?;
    skin.render_description(&mut pixmap.as_mut(), text, scale);
    Some(DescriptionTile {
        text: text.to_owned(),
        scale,
        theme: theme.to_owned(),
        size,
        pixmap,
    })
}
struct Runtime {
    connection: Connection,
    queue: wayland_client::EventQueue<App>,
    app: App,
}
struct App {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shell: LayerShell,
    shm: Shm,
    surfs: Vec<Surf>,
    pointer: Option<wl_pointer::WlPointer>,
    /// `wp_cursor_shape`: um jogo esconde o cursor, e sem pedir a seta o menu o herdaria
    /// invisível. Sem o protocolo no compositor, o cursor fica como está.
    cursor_shapes: Option<CursorShapeManager>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    /// A janela ativa está em tela cheia: o menu não pede o teclado.
    fullscreen: bool,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    modifiers: Modifiers,
    fm: Option<fmanager::WpFractionalScaleManagerV1>,
    vm: Option<wp_viewporter::WpViewporter>,
    presentation: Option<wp_presentation::WpPresentation>,
    clock: u32,
    session: Option<Session>,
    thumbnail_protocol: Option<ZkdeScreencastUnstableV1>,
    thumbnail_capture: Option<WindowThumbs>,
    thumbnail_requested: Option<(usize, (usize, usize))>,
    thumbnail_frames: HashMap<usize, tiny_skia::Pixmap>,
    /// Houve `close` de streams Wayland pendentes: aguarda um `wl_display.sync` antes da próxima
    /// página para o KWin desmontar os nós antigos antes do `sync` do PipeWire.
    thumbnail_barrier_needed: bool,
    thumbnail_barrier: Option<u64>,
    thumbnail_barrier_gen: u64,
    /// O menu que acabou de fechar, ainda desenhando a animação de fechar (sem entrada).
    closing: Option<Closing>,
    tile: Option<tiny_skia::Pixmap>,
    /// Trabalhos com pílula em andamento.
    pill_ops: PillOps,
    /// Surface da pílula, só enquanto visível.
    pill: Option<PillSurf>,
    pill_tile: Option<tiny_skia::Pixmap>,
    /// O compositor fechou a pílula: ela só volta com um trabalho novo.
    pill_blocked: bool,
    last_choice: Option<Choice>,
    /// Saída onde o menu foi usado por último.
    last_output: Option<wl_output::WlOutput>,
    /// A thread de ícones nasce na primeira abertura: com o menu nunca aberto
    /// nada é lido do tema.
    icons: IconLoader,
    /// Temas do menu e das pílulas, com os `Skin` (as fontes) já montados.
    skins: Skins,
    /// Temas que chegaram durante a animação de fechar: entram no fim dela, para o fechamento
    /// terminar no tema em que começou (ex.: o fim do "Testar na tela").
    pending_themes: PendingThemes,
    /// Buffers da fusão entre temas, só enquanto ela dura.
    fusion: FusionBuffers,
    /// Descrição ao lado do item em foco (`show_descriptions` da configuração).
    show_descriptions: bool,
    /// Última caixa de descrição desenhada: refeita só quando o texto, a escala ou o tema mudam.
    description: Option<DescriptionTile>,
    /// Dica de fechar do seletor radial ([`switcher_hint`]), desenhada uma vez por texto,
    /// tema e escala.
    switcher_hint: Option<DescriptionTile>,
    /// Botão do controle que fecha a janela no seletor (vai para cada sessão aberta).
    pad_close: Option<u16>,
    last_scale: f32,
    deadline: Option<Instant>,
    first_ring: bool,
    request_ns: u64,
    tx: Sender<DaemonEvent>,
}
fn clock_ns(clock: u32) -> io::Result<u64> {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ponteiro válido e clock_id anunciado pelo compositor, verificado pelo retorno.
    if unsafe { libc::clock_gettime(clock as libc::clockid_t, &mut t) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64)
}
/// Única espera do laço: fd Wayland e fd de controle, mais o prazo de abertura
/// (`timeout_ms` = -1 com o menu fechado: sem timer em repouso).
fn wait_fds(fds: &mut [libc::pollfd], timeout_ms: i32) -> io::Result<()> {
    loop {
        // SAFETY: slice inicializado e válido durante poll; nfds vem do comprimento real.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
impl Runtime {
    fn connect(tx: Sender<DaemonEvent>, icon_wake: UnixStream) -> io::Result<Self> {
        let connection = Connection::connect_to_env().map_err(io_error)?;
        let (globals, queue) = registry_queue_init(&connection).map_err(io_error)?;
        let qh = queue.handle();
        let app = App {
            registry_state: RegistryState::new(&globals),
            seat_state: SeatState::new(&globals, &qh),
            output_state: OutputState::new(&globals, &qh),
            compositor: CompositorState::bind(&globals, &qh).map_err(io_error)?,
            shell: LayerShell::bind(&globals, &qh).map_err(io_error)?,
            shm: Shm::bind(&globals, &qh).map_err(io_error)?,
            surfs: Vec::new(),
            pointer: None,
            cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
            cursor_device: None,
            fullscreen: false,
            keyboard: None,
            modifiers: Modifiers::default(),
            fm: globals.bind(&qh, 1..=1, ()).ok(),
            vm: globals.bind(&qh, 1..=1, ()).ok(),
            presentation: globals.bind(&qh, 1..=2, ()).ok(),
            clock: 1,
            session: None,
            thumbnail_protocol: globals.bind(&qh, 1..=4, ()).ok(),
            thumbnail_capture: None,
            thumbnail_requested: None,
            thumbnail_frames: HashMap::new(),
            thumbnail_barrier_needed: false,
            thumbnail_barrier: None,
            thumbnail_barrier_gen: 0,
            closing: None,
            tile: None,
            pill_ops: PillOps::default(),
            pill: None,
            pill_tile: None,
            pill_blocked: false,
            last_choice: None,
            last_output: None,
            icons: IconLoader::new(icon_wake),
            skins: Skins::new(Vec::new()),
            pending_themes: PendingThemes::default(),
            fusion: FusionBuffers::default(),
            show_descriptions: true,
            description: None,
            switcher_hint: None,
            pad_close: Some(PAD_CLOSE_DEFAULT),
            last_scale: 1.0,
            deadline: None,
            first_ring: false,
            request_ns: 0,
            tx,
        };
        let mut runtime = Self {
            connection,
            queue,
            app,
        };
        runtime
            .queue
            .roundtrip(&mut runtime.app)
            .map_err(io_error)?;
        Ok(runtime)
    }
    fn run(mut self, commands: Receiver<Command>, mut wake: UnixStream) -> io::Result<()> {
        // Fim do laço (inclusive por pânico): sem overlay, ninguém segura o teclado.
        let _keyboard = ReleaseKeyboardOnDrop;
        let result = (|| {
            let mut thumbnails_ready = false;
            loop {
                self.queue
                    .dispatch_pending(&mut self.app)
                    .map_err(io_error)?;
                for command in commands.try_iter() {
                    match command {
                        Command::Open(menu, mode, theme, generation, request) => {
                            if menu_invalid(&menu, mode) {
                                self.app.refuse_open(generation, "menu inválido");
                                continue;
                            }
                            if let Err(error) = self.app.open(
                                menu,
                                mode,
                                theme.as_deref(),
                                generation,
                                request,
                                &self.queue.handle(),
                            ) {
                                self.app.refuse_open(generation, error);
                            } else {
                                self.app.preload_icons();
                            }
                        }
                        Command::Release => {
                            let decision = self
                                .app
                                .session
                                .as_mut()
                                .map(Session::release)
                                .unwrap_or(Decision::None);
                            self.app.decide(decision);
                        }
                        Command::Close => self.app.finish(Some(MenuOutcome::Cancelled)),
                        Command::UpdateSwitcher(menu, generation, renewed) => {
                            self.app.update_switcher(menu, generation, renewed);
                        }
                        Command::PadAim(x, y, source) => {
                            let decision = self
                                .app
                                .session
                                .as_mut()
                                .map_or(Decision::None, |s| s.pad_aim(x, y, source));
                            self.app.decide(decision);
                        }
                        Command::PadRight(x, y) => {
                            if let Some(s) = self.app.session.as_mut() {
                                s.pad_right(x, y, Instant::now());
                            }
                        }
                        Command::PadRelease(stay_open) => {
                            let decision = self
                                .app
                                .session
                                .as_mut()
                                .map_or(Decision::None, |s| s.pad_release(stay_open));
                            self.app.decide(decision);
                        }
                        Command::PadConfirm => {
                            let decision = self
                                .app
                                .session
                                .as_mut()
                                .map_or(Decision::None, Session::pad_confirm);
                            self.app.decide(decision);
                        }
                        Command::PadCancel => {
                            let decision = self
                                .app
                                .session
                                .as_mut()
                                .map_or(Decision::None, Session::pad_cancel);
                            self.app.decide(decision);
                        }
                        Command::PadShortcut(code) => {
                            let decision = self
                                .app
                                .session
                                .as_mut()
                                .map_or(Decision::None, |s| s.pad_shortcut(code));
                            self.app.decide(decision);
                        }
                        Command::PillBegin {
                            id,
                            label,
                            near,
                            since,
                            recording,
                            level,
                            theme,
                        } => {
                            self.app.pill_blocked = false;
                            self.app.pill_ops.begin(PillOp {
                                id,
                                label: Cow::Borrowed(label),
                                near,
                                since,
                                notice_until: None,
                                info: false,
                                swatch: None,
                                recording,
                                level,
                                // A escolha que disparou este trabalho (o menu fecha antes da
                                // ação começar); fica com ele até o fim.
                                choice: self.app.last_choice.clone(),
                                theme,
                                offer: None,
                            });
                        }
                        Command::PillNotice {
                            id,
                            text,
                            near,
                            since,
                            info,
                            swatch,
                            theme,
                        } => {
                            self.app.pill_blocked = false;
                            let ttl = if info { PILL_INFO } else { PILL_NOTICE };
                            self.app.pill_ops.begin(PillOp {
                                id,
                                label: Cow::Owned(text),
                                near,
                                since,
                                notice_until: Some(since + ttl),
                                info,
                                swatch,
                                recording: false,
                                level: None,
                                choice: self.app.last_choice.clone(),
                                theme,
                                offer: None,
                            });
                        }
                        Command::PillOffer {
                            id,
                            label,
                            offer,
                            since,
                            theme,
                        } => {
                            self.app.pill_blocked = false;
                            self.app
                                .pill_ops
                                .begin(offer.into_op(id, label, since, theme));
                        }
                        Command::PillEnd(id) => self.app.pill_ops.end(id),
                        Command::MicUnavailable => integration_error(
                            &self.app.tx,
                            "medidor de microfone indisponível; usando animação",
                        ),
                        Command::PillClear => self.app.pill_ops.clear_works(),
                        Command::SetThemes(themes) => {
                            let closing = self.app.closing.is_some();
                            if let Some(themes) = self.app.pending_themes.offer(closing, themes) {
                                self.app.set_themes(themes);
                            }
                        }
                        Command::SetDescriptions(show) => self.app.set_descriptions(show),
                        Command::SetPadCloseButton(code) => self.app.set_pad_close_button(code),
                        Command::SetFullscreen(on) => self.app.fullscreen = on,
                        Command::Shutdown => return Ok(()),
                    }
                }
                let ready = std::mem::take(&mut thumbnails_ready);
                self.app.update_thumbnails(ready, &self.queue.handle());
                if self.app.icons.drain() {
                    self.app.icons_arrived();
                }
                let entered = self
                    .app
                    .session
                    .as_ref()
                    .is_some_and(|s| s.center.is_some());
                if enter_timed_out(self.app.deadline, entered, Instant::now()) {
                    if self.app.pad_center_without_pointer() {
                        tracing::info!("sem ponteiro: menu do controle no centro da tela");
                    } else {
                        tracing::warn!("sem wl_pointer.enter no prazo; abertura cancelada");
                        self.app.finish_now(Some(MenuOutcome::Cancelled));
                    }
                }
                // Analógico direito firme numa fatia: ativa o item.
                if let Some(session) = self.app.session.as_mut() {
                    let decision = session.pad_tick(Instant::now());
                    self.app.decide(decision);
                }
                // Fim da animação de fechar: a surface some (mesmo sem frame callback).
                if self
                    .app
                    .closing
                    .as_ref()
                    .is_some_and(|c| c.done(Instant::now()))
                {
                    self.app.end_closing();
                }
                // Usa o instante anterior à sincronização ao escolher o próximo prazo:
                // os 150 ms podem vencer durante o desenho ou flush.
                let pill_now = Instant::now();
                self.app.sync_pill(&self.queue.handle());
                if let Err(error) = self.app.draw_dirty(&self.queue.handle()) {
                    self.app.abort(error);
                }
                self.app
                    .request_thumbnails(&self.connection.display(), &self.queue.handle());
                if let Err(error) = self.app.draw_pill(&self.queue.handle()) {
                    integration_error(&self.app.tx, error);
                    self.app.hide_pill();
                    self.app.pill_blocked = true;
                }
                // Menu sumiu e o `leave` não veio: confirma com o compositor antes de soltar.
                if MENU_KEYBOARD.is_held()
                    && self.app.session.is_none()
                    && self.app.surfs.is_empty()
                {
                    self.connection
                        .display()
                        .sync(&self.queue.handle(), FocusSync);
                }
                let flush_blocked = match self.connection.flush() {
                    Ok(()) => false,
                    Err(wayland_client::backend::WaylandError::Io(e))
                        if e.kind() == io::ErrorKind::WouldBlock =>
                    {
                        true
                    }
                    Err(e) => return Err(io_error(e)),
                };
                let Some(guard) = self.queue.prepare_read() else {
                    continue;
                };
                let mut fds = [
                    libc::pollfd {
                        fd: self.connection.as_fd().as_raw_fd(),
                        events: libc::POLLIN | if flush_blocked { libc::POLLOUT } else { 0 },
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wake.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: self
                            .app
                            .thumbnail_capture
                            .as_ref()
                            .map_or(-1, WindowThumbs::fd),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                let now = Instant::now();
                let deadline = [
                    pending_enter_deadline(
                        self.app.deadline,
                        self.app
                            .session
                            .as_ref()
                            .is_some_and(|s| s.center.is_some()),
                    ),
                    self.app.pill_ops.next_deadline(pill_now),
                    self.app.session.as_ref().and_then(Session::pad_deadline),
                    self.app.closing.as_ref().map(|c| c.until),
                    self.app
                        .thumbnail_capture
                        .as_ref()
                        .map(WindowThumbs::deadline),
                ]
                .into_iter()
                .flatten()
                .min();
                wait_fds(&mut fds, poll_timeout_ms(deadline, now))?;
                thumbnails_ready = fds[2].revents != 0;
                if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    drop(guard);
                    return Err(io::Error::other("conexão Wayland encerrada"));
                }
                if fds[0].revents & libc::POLLIN != 0 {
                    // O fd pode acordar com uma mensagem parcial. O Wayland mantém os
                    // bytes recebidos e pede outra espera quando ainda não há evento.
                    match guard.read() {
                        Ok(_) => {}
                        Err(wayland_client::backend::WaylandError::Io(e))
                            if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(e) => return Err(io_error(e)),
                    }
                } else {
                    drop(guard);
                }
                if fds[1].revents & libc::POLLIN != 0 {
                    let mut bytes = [0; 128];
                    loop {
                        match wake.read(&mut bytes) {
                            Ok(0) => return Ok(()),
                            Ok(_) => {}
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e),
                        }
                    }
                }
            }
        })();
        // Wayland caiu (ou `Shutdown`): o menu aberto recebe o desfecho, para o estado não ficar
        // com um menu que nunca fecha. No `Shutdown` o daemon já saiu do laço e o ignora.
        self.app.finish_now(Some(MenuOutcome::Cancelled));
        self.app.hide_pill();
        let _ = self.connection.flush();
        result
    }
}
impl App {
    fn find(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.surfs
            .iter()
            .position(|s| s.layer.wl_surface() == surface)
    }
    fn make_surface(&self, qh: &QueueHandle<Self>, output: Option<&wl_output::WlOutput>) -> Surf {
        let s = self.compositor.create_surface(qh);
        let l =
            self.shell
                .create_layer_surface(qh, s, Layer::Overlay, Some("toolbox-radial"), output);
        let surf = Surf::new(l, output.cloned(), self, qh);
        let l = &surf.layer;
        l.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        l.set_size(0, 0);
        l.set_exclusive_zone(-1);
        l.set_keyboard_interactivity(keyboard_interactivity_for(false, false, false));
        l.wl_surface().set_input_region(None);
        l.commit();
        surf
    }
    /// Abre uma surface por saída: só a que receber `enter` sobrevive.
    fn open(
        &mut self,
        menu: Menu,
        mode: OpenMode,
        theme: Option<&str>,
        generation: u64,
        request: OpenRequest,
        qh: &QueueHandle<Self>,
    ) -> io::Result<()> {
        // Um menu novo vence: o aberto é cancelado e o que fechava some na hora.
        self.finish_now(Some(MenuOutcome::Cancelled));
        self.request_ns = clock_ns(self.clock)?
            .saturating_sub(request.requested.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        let outputs: Vec<wl_output::WlOutput> = self.output_state.outputs().collect();
        if outputs.is_empty() {
            let surf = self.make_surface(qh, None);
            self.surfs.push(surf);
        } else {
            for output in &outputs {
                let surf = self.make_surface(qh, Some(output));
                self.surfs.push(surf);
            }
        }
        // O tema do botão vence o geral; as gavetas, os dois.
        let root = self.skins.known(theme).to_owned();
        let mut session = Session::with_theme(menu, mode, root);
        session.generation = generation;
        session.mru_release_target = request.mru_release_target;
        session.pad = request.pad;
        session.screen_center = request.screen_center;
        session.pad_close = self.pad_close;
        self.session = Some(session);
        self.deadline = Some(Instant::now() + CONFIGURE_DEADLINE);
        self.first_ring = false;
        tracing::debug!(surfaces = self.surfs.len(), "abertura solicitada");
        Ok(())
    }
    /// Troca os temas: a pílula visível é refeita no tamanho novo, se o tema dela mudou, e o
    /// menu aberto, redesenhado.
    fn set_themes(&mut self, themes: Vec<OverlayTheme>) {
        if let Some((general, motion, backdrop)) = themes.first() {
            tracing::debug!(
                tema = %general.name,
                time_scale = motion.time_scale,
                amplitude = motion.amplitude,
                loop_on = motion.loop_on,
                fundo = ?backdrop,
                outros = themes.len() - 1,
                "temas do overlay"
            );
        }
        let new = Skins::new(themes);
        // Cada recarga e cada início e fim do "Testar na tela" reenviam os temas: a pílula de
        // um trabalho em andamento só some (e volta refeita) se o tema dela mudou.
        let pill_theme = self.pill.as_ref().map(|p| p.theme.clone());
        let old = std::mem::replace(&mut self.skins, new);
        if let Some(theme) = pill_theme
            && !old.same_as(&self.skins, theme.as_deref())
        {
            self.hide_pill();
        }
        if let Some(session) = &mut self.session {
            session.glyphs.clear();
            session.glyph_sizes.clear();
        }
        self.description = None;
        for surf in &mut self.surfs {
            surf.dirty = true;
        }
    }
    /// Botão do controle que fecha a janela no seletor: vale já no seletor aberto, e a dica
    /// é redesenhada.
    fn set_pad_close_button(&mut self, code: Option<u16>) {
        if self.pad_close == code {
            return;
        }
        self.pad_close = code;
        if let Some(session) = self.session.as_mut() {
            session.pad_close = code;
        }
        for surf in &mut self.surfs {
            surf.dirty = true;
        }
    }
    /// Prepara em `self.switcher_hint` a dica de fechar do seletor radial na surface `idx`
    /// ([`switcher_hint`]). `None` fora do seletor radial.
    fn prepare_switcher_hint(&mut self, idx: usize) -> Option<()> {
        let session = self.session.as_ref();
        let text = switcher_hint(session, self.pad_close)?;
        let theme = session?.level_theme.clone();
        let scale = self.surfs.get(idx)?.scale();
        let fresh = self
            .switcher_hint
            .as_ref()
            .is_some_and(|d| d.text == text && d.scale == scale && d.theme == theme);
        if !fresh {
            self.switcher_hint = text_tile(&mut self.skins, &text, &theme, scale);
        }
        self.switcher_hint.as_ref().map(|_| ())
    }
    /// Liga ou desliga as descrições; o menu aberto é redesenhado.
    fn set_descriptions(&mut self, show: bool) {
        // Toda recarga da configuração reenvia o valor: sem mudança, nada a redesenhar.
        if self.show_descriptions == show {
            return;
        }
        self.show_descriptions = show;
        if !show {
            self.description = None;
        }
        for surf in &mut self.surfs {
            surf.dirty = true;
        }
    }
    /// Prepara em `self.description` a caixa de descrição do item em foco na surface `idx` (a
    /// mesma da última vez, ou desenhada agora). `None` com as descrições desligadas, sem item
    /// em foco ou sem texto: com o menu fechado, nada é desenhado. A caixa fica em `self` mesmo
    /// quando o `draw` desiste do quadro (sem buffer livre), para não ser redesenhada à toa.
    fn prepare_description(&mut self, idx: usize) -> Option<()> {
        if !self.show_descriptions {
            return None;
        }
        let session = self.session.as_ref()?;
        session.center?;
        let Hit::Item(i) = session.selection() else {
            return None;
        };
        let text = session.items().get(i)?.description();
        let theme = session.level_theme.clone();
        let scale = self.surfs.get(idx)?.scale();
        self.ensure_description(&text, &theme, scale)
    }
    /// Garante em `self.description` a caixa de `text` na escala `scale`. `None` sem texto ou
    /// se o pixmap não puder ser alocado.
    fn ensure_description(&mut self, text: &str, theme: &str, scale: f32) -> Option<()> {
        let fresh = self
            .description
            .as_ref()
            .is_some_and(|d| d.text == text && d.scale == scale && d.theme == theme);
        if !fresh {
            self.description = text_tile(&mut self.skins, text, theme, scale);
        }
        self.description.as_ref().map(|_| ())
    }
    /// Pede à thread de ícones os ícones do menu no último tamanho usado, sem
    /// esperar: a carga corre enquanto o compositor configura a surface.
    fn preload_icons(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.mode == OpenMode::HeldThumbnails {
            let px = thumbnail_icon_size(self.last_scale);
            for name in session.items().iter().filter_map(|item| item.icon.as_ref()) {
                self.icons.request((name.clone(), px));
            }
            return;
        }
        let index = self.skins.index(Some(&session.level_theme));
        let skin = self.skins.get(index);
        let px = skin.icon_px(&layout(session.items().len(), self.last_scale));
        session.prepare_glyphs(skin.theme(), &self.skins, px);
        for (index, item) in session.items().iter().enumerate() {
            if session
                .glyphs
                .iter()
                .find_map(|((path, item_index, size), glyph)| {
                    (path == &session.path && *item_index == index && *size == px).then_some(glyph)
                })
                .is_some_and(Option::is_some)
            {
                continue;
            }
            if let Some(name) = item.icon.as_deref() {
                self.icons.request((name.to_owned(), px));
            }
        }
    }

    /// Ícones novos: redesenha o anel visível (a sondagem não desenha ícones).
    fn icons_arrived(&mut self) {
        if self.session.as_ref().is_some_and(|s| s.center.is_some()) {
            for surf in &mut self.surfs {
                surf.dirty = true;
            }
        }
    }
    /// Mantém só a surface `idx` (a do cursor) e destrói as demais.
    fn keep_only(&mut self, idx: usize) {
        let keep = self.surfs.swap_remove(idx);
        self.last_output = keep.output.clone();
        for other in self.surfs.drain(..) {
            other.destroy();
        }
        self.surfs.push(keep);
    }
    /// Menu do controle sem `wl_pointer.enter` (ponteiro travado por um jogo, ou fora desta
    /// saída): em vez de cancelar, centra o menu na primeira surface já configurada. `false` se
    /// a sessão não é do controle ou nenhuma surface chegou a ser configurada.
    fn pad_center_without_pointer(&mut self) -> bool {
        if !self
            .session
            .as_ref()
            .is_some_and(|s| s.pad && s.center.is_none())
        {
            return false;
        }
        let Some((w, h)) = self.surfs.iter().find_map(|surf| {
            (surf.configured && surf.width > 0 && surf.height > 0)
                .then_some((f64::from(surf.width), f64::from(surf.height)))
        }) else {
            return false;
        };
        let decision = self.session.as_mut().map_or(Decision::None, |s| {
            s.bounds = Some((w, h));
            s.enter((w / 2.0, h / 2.0))
        });
        self.deadline = None;
        self.decide(decision);
        true
    }
    /// Devolve o foco de teclado imediatamente ao aplicativo anterior.
    fn release_keyboard_interactivity(&self) {
        let mode = keyboard_interactivity_for(false, true, false);
        for surf in &self.surfs {
            surf.layer.set_keyboard_interactivity(mode);
            surf.layer.commit();
        }
    }
    /// Fecha o menu com a animação do tema: o foco de teclado volta ao app antes do desfecho,
    /// o desfecho vai para o daemon agora e a entrada passa a atravessar a surface; ela some
    /// quando o fechamento termina.
    fn finish(&mut self, outcome: Option<MenuOutcome>) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.mode == OpenMode::HeldThumbnails)
        {
            self.finish_now(outcome);
            return;
        }
        self.end_closing();
        self.release_keyboard_interactivity();
        let animate = matches!(self.surfs.as_slice(), [surf] if surf.configured);
        let chosen = matches!(outcome, Some(MenuOutcome::Selected(_)));
        // O fechamento é do nível visível, no tema dele (uma fusão em curso para ali).
        let level = self.session.as_ref().map(|s| s.level_theme.clone());
        let skin = &*self.skins.skin(level.as_deref());
        let closing = begin_close(
            self.session.take(),
            outcome,
            |s| {
                if animate {
                    skin.closing_ms(s.items().len(), chosen)
                } else {
                    0.0
                }
            },
            Instant::now(),
            &self.tx,
        );
        self.deadline = None;
        let Some(closing) = closing else {
            self.destroy_surfaces();
            return;
        };
        // Região de entrada vazia: cliques e movimento já vão para quem está embaixo.
        match Region::new(&self.compositor) {
            Ok(region) => {
                for surf in &mut self.surfs {
                    surf.layer
                        .wl_surface()
                        .set_input_region(Some(region.wl_region()));
                    surf.layer.commit();
                    surf.dirty = true;
                }
            }
            Err(error) => {
                // Sem região, a surface pegaria o ponteiro: fecha sem animar.
                integration_error(&self.tx, error);
                self.destroy_surfaces();
                return;
            }
        }
        tracing::debug!("menu fechando com animação; entrada já liberada");
        self.closing = Some(closing);
    }
    /// Fecha na hora, sem animação (outra abertura, erro, compositor fechou a surface).
    fn finish_now(&mut self, outcome: Option<MenuOutcome>) {
        self.clear_thumbnails();
        self.end_closing();
        let session = self.session.take();
        self.destroy_surfaces();
        self.deadline = None;
        if let (Some(session), Some(outcome)) = (session, outcome) {
            let _ = self.tx.send(DaemonEvent::Menu {
                generation: session.generation,
                outcome,
            });
        }
    }
    /// Termina o fechamento animado em curso (se houver) e libera a surface dele.
    /// Os temas que chegaram durante o fechamento entram agora.
    fn end_closing(&mut self) {
        if self.closing.take().is_some() {
            self.destroy_surfaces();
        }
        if let Some(themes) = self.pending_themes.take() {
            self.set_themes(themes);
        }
    }
    fn destroy_surfaces(&mut self) {
        let had = !self.surfs.is_empty();
        for surf in self.surfs.drain(..) {
            surf.destroy();
        }
        self.tile = None;
        self.fusion.release();
        if had {
            tracing::debug!("overlay fechado e buffers liberados");
        }
    }
    fn decide(&mut self, decision: Decision) {
        match decision {
            Decision::None => {}
            Decision::Changed => {
                self.settle_level();
                for surf in &mut self.surfs {
                    surf.dirty = true;
                }
            }
            Decision::Selected(path) => {
                self.remember_choice();
                self.finish(Some(MenuOutcome::Selected(path)));
            }
            Decision::Triggered { path, action } => {
                self.remember_choice();
                if let Some(session) = self.session.as_ref() {
                    let _ = self.tx.send(DaemonEvent::Menu {
                        generation: session.generation,
                        outcome: MenuOutcome::Triggered { path, action },
                    });
                }
                for surf in &mut self.surfs {
                    surf.dirty = true;
                }
            }
            Decision::CloseWindow(path) => {
                if let Some(session) = self.session.as_ref() {
                    let _ = self.tx.send(DaemonEvent::Menu {
                        generation: session.generation,
                        outcome: MenuOutcome::CloseWindow(path),
                    });
                }
                for surf in &mut self.surfs {
                    surf.dirty = true;
                }
            }
            Decision::Cancelled => self.finish(Some(MenuOutcome::Cancelled)),
        }
    }
    /// A lista nova do seletor `generation` (uma janela fechou) chega com outra geração: os
    /// desfechos seguintes saem com `renewed`, e o daemon descarta os da lista velha. Se esse
    /// seletor já fechou (ou outro menu o substituiu), `renewed` recebe o seu `Cancelled`,
    /// porque o daemon já está nela.
    fn update_switcher(&mut self, menu: Menu, generation: u64, renewed: u64) {
        let plan = switcher_update(
            self.session.as_ref(),
            self.closing.is_some(),
            &menu,
            generation,
        );
        let session = match (plan, self.session.as_mut()) {
            (SwitcherUpdate::Replace, Some(session)) => session,
            (SwitcherUpdate::Close, Some(session)) => {
                // A lista não pode ser mostrada: o seletor fecha, na geração em que o daemon já
                // está (o daemon fecha antes, com a lista vazia; isto é a rede de segurança).
                tracing::debug!(generation, renewed, "lista nova inválida: seletor fechado");
                session.generation = renewed;
                self.finish(Some(MenuOutcome::Cancelled));
                return;
            }
            _ => {
                tracing::debug!(
                    generation,
                    renewed,
                    "lista nova de um seletor que já fechou"
                );
                let _ = self.tx.send(DaemonEvent::Menu {
                    generation: renewed,
                    outcome: MenuOutcome::Cancelled,
                });
                return;
            }
        };
        // Não falha: `switcher_update` já recusou a lista vazia.
        let replaced = session.replace_menu(menu);
        debug_assert!(replaced);
        session.generation = renewed;
        tracing::debug!(itens = session.menu.items.len(), "seletor com a lista nova");
        if session.mode == OpenMode::HeldThumbnails {
            self.clear_thumbnails();
        }
        self.description = None;
        self.preload_icons();
        self.decide(Decision::Changed);
    }
    /// Depois de entrar numa gaveta ou voltar: o tema do nível novo, e a fusão se ele mudou.
    fn settle_level(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let skins = &mut self.skins;
        let changed =
            session.settle_level(Instant::now(), |theme| skins.skin(Some(theme)).fusion_ms());
        if changed {
            tracing::debug!(fusao = session.fusion.is_some(), "tema do nível mudou");
            self.description = None;
        }
    }
    /// A abertura da geração `generation` falhou (menu inválido ou erro antes de a sessão
    /// nascer): o menu aberto, se houver, é cancelado com a geração dele, como numa abertura
    /// normal, e a geração pedida recebe o seu `Cancelled`, porque o estado do daemon já está
    /// nela e sem desfecho ficaria com um menu aberto para sempre.
    fn refuse_open(&mut self, generation: u64, error: impl std::fmt::Display) {
        integration_error(&self.tx, error);
        let current = self.session.as_ref().map(|s| s.generation);
        self.finish_now(Some(MenuOutcome::Cancelled));
        // Se a sessão nova chegou a nascer, o `finish_now` já mandou o desfecho dela.
        if current != Some(generation) {
            let _ = self.tx.send(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Cancelled,
            });
        }
    }
    /// Erro de integração durante uma sessão: cancela a sessão e segue viva.
    fn abort(&mut self, error: impl std::fmt::Display) {
        integration_error(&self.tx, error);
        self.finish_now(Some(MenuOutcome::Cancelled));
    }
    /// Guarda onde o item foi escolhido (o ponteiro, ou o centro sem ele) e em que saída.
    fn remember_choice(&mut self) {
        let (Some(session), [surf]) = (self.session.as_ref(), self.surfs.as_slice()) else {
            return;
        };
        let Some(point) = session.cursor.or(session.center) else {
            return;
        };
        let bounds = (surf.configured && surf.width > 0 && surf.height > 0)
            .then_some((f64::from(surf.width), f64::from(surf.height)));
        self.last_output = surf.output.clone();
        self.last_choice = Some(Choice {
            output: surf.output.clone(),
            point,
            bounds,
            at: Instant::now(),
        });
    }
    fn is_pill(&self, surface: &wl_surface::WlSurface) -> bool {
        self.pill
            .as_ref()
            .is_some_and(|p| p.surf.layer.wl_surface() == surface)
    }
    fn hide_pill(&mut self) {
        if let Some(pill) = self.pill.take() {
            pill.surf.destroy();
            self.pill_tile = None;
            tracing::debug!("pílula escondida");
        }
    }
    /// Cria, troca ou destrói a surface da pílula conforme os trabalhos em andamento.
    fn sync_pill(&mut self, qh: &QueueHandle<Self>) {
        let now = Instant::now();
        self.pill_ops.expire(now);
        let wanted = if self.pill_blocked || self.session.is_some() {
            None
        } else {
            self.pill_ops.shown(now).cloned()
        };
        let Some(op) = wanted else {
            self.hide_pill();
            return;
        };
        if self.pill.as_ref().is_some_and(|p| p.id == op.id) {
            return;
        }
        self.hide_pill();
        let notice = op.notice_until.is_some();
        let clickable = op.offer.is_some();
        let skin = self.skins.pill(op.theme.as_deref());
        let (w, h) = if clickable {
            let (w, h) = skin.pill_notice_size(&op.label);
            (w + PILL_CLOSE_W, h)
        } else if notice {
            skin.pill_notice_size(&op.label)
        } else if op.recording {
            skin.pill_recording_status_size(&op.label)
        } else {
            skin.pill_size(&op.label)
        };
        let (output, place) =
            pill_place(&op, self.last_output.as_ref(), (f64::from(w), f64::from(h)));
        // Região de entrada vazia: os cliques atravessam a pílula. Sem ela, nada de pílula.
        let region = match Region::new(&self.compositor) {
            Ok(region) => region,
            Err(error) => {
                integration_error(&self.tx, error);
                self.pill_blocked = true;
                return;
            }
        };
        let s = self.compositor.create_surface(qh);
        let l = self.shell.create_layer_surface(
            qh,
            s,
            Layer::Overlay,
            Some("toolbox-pill"),
            output.as_ref(),
        );
        let surf = Surf::new(l, output, self, qh);
        let l = &surf.layer;
        match place {
            PillPlace::Near((x, y)) => {
                // Coordenadas da saída inteira, como as do menu (que ignora o painel).
                l.set_anchor(Anchor::TOP | Anchor::LEFT);
                l.set_margin(y, 0, 0, x);
                l.set_exclusive_zone(-1);
            }
            PillPlace::Bottom => {
                // Zona exclusiva 0: o compositor desconta o painel e a pílula fica acima dele.
                l.set_anchor(Anchor::BOTTOM);
                l.set_margin(0, 0, PILL_BOTTOM_MARGIN, 0);
            }
        }
        l.set_size(w, h);
        l.set_keyboard_interactivity(KeyboardInteractivity::None);
        // A clicável recebe o ponteiro; teclado nunca (o foco fica no app de baixo).
        if !clickable {
            l.wl_surface().set_input_region(Some(region.wl_region()));
        }
        l.commit();
        tracing::debug!(
            clickable,
            near = matches!(place, PillPlace::Near(_)),
            "pílula aberta"
        );
        self.pill = Some(PillSurf {
            id: op.id,
            surf,
            label: op.label,
            notice,
            info: op.info,
            swatch: op.swatch,
            recording: op.recording,
            level: op.level,
            started: now,
            theme: op.theme,
            clickable,
        });
    }
    /// Um quadro da pílula, a cada frame callback enquanto ela está visível.
    fn draw_pill(&mut self, qh: &QueueHandle<Self>) -> io::Result<()> {
        let Some(pill) = self.pill.as_mut() else {
            return Ok(());
        };
        let surf = &mut pill.surf;
        if !surf.configured || !surf.dirty || surf.frame_pending {
            return Ok(());
        }
        let scale = surf.scale();
        let w = (surf.width as f32 * scale).ceil() as i32;
        let h = (surf.height as f32 * scale).ceil() as i32;
        if w <= 0 || h <= 0 || w > 4096 || h > 1024 {
            return Err(io::Error::other("dimensões da pílula fora do limite"));
        }
        if self
            .pill_tile
            .as_ref()
            .is_none_or(|t| t.width() != w as u32 || t.height() != h as u32)
        {
            self.pill_tile = Some(
                tiny_skia::Pixmap::new(w as u32, h as u32)
                    .ok_or_else(|| io::Error::other("falha ao alocar a pílula"))?,
            );
        }
        let Some(tile) = self.pill_tile.as_mut() else {
            return Ok(());
        };
        let skin = self.skins.pill(pill.theme.as_deref());
        if pill.clickable {
            skin.render_pill_info(&mut tile.as_mut(), &pill.label, scale);
            draw_pill_close(tile, skin.theme().info.text, scale);
        } else if let (true, Some(rgb)) = (pill.notice && pill.info, pill.swatch) {
            skin.render_pill_color(&mut tile.as_mut(), &pill.label, rgb, scale);
        } else if pill.notice && pill.info {
            skin.render_pill_info(&mut tile.as_mut(), &pill.label, scale);
        } else if pill.notice {
            skin.render_pill_notice(&mut tile.as_mut(), &pill.label, scale);
        } else if pill.recording {
            let phase = pill.started.elapsed().as_secs_f32() * PILL_PULSE_HZ;
            skin.render_pill_recording_status(
                &mut tile.as_mut(),
                &pill.label,
                scale,
                phase,
                pill.level.as_ref().and_then(mic_level::Level::get),
            );
        } else {
            let phase = pill.started.elapsed().as_secs_f32() * PILL_SPIN_HZ;
            skin.render_pill(&mut tile.as_mut(), &pill.label, scale, phase);
        }
        // Entrada da versão (sobe, salta, digita…), contada de quando a pílula apareceu.
        let entry_ms = pill.started.elapsed().as_secs_f32() * 1000.0;
        skin.pill_entry(&mut tile.as_mut(), entry_ms, scale);
        let s = surf.layer.wl_surface().clone();
        if let Some(v) = &surf.viewport {
            s.set_buffer_scale(1);
            v.set_destination(surf.width as i32, surf.height as i32);
        } else {
            s.set_buffer_scale(scale as i32);
        }
        surf.ensure_buffers(&self.shm, w, h, 2)?;
        let full = Rect { x: 0, y: 0, w, h };
        let n = surf.bufs.len();
        let Some(pool) = surf.pool.as_mut() else {
            return Ok(());
        };
        let mut picked = None;
        for k in 1..=n {
            let i = (surf.cur + k) % n;
            if let Some(canvas) = surf.bufs[i].buffer.canvas(pool) {
                blit_tile(tile.data(), w, (0, 0), canvas, w, full);
                picked = Some(i);
                break;
            }
        }
        // Nenhum buffer livre: tenta de novo quando o `release` acordar o laço.
        let Some(i) = picked else {
            return Ok(());
        };
        surf.cur = i;
        s.damage_buffer(0, 0, w, h);
        // Avisos e temas sem indicador não pedem nem mesmo um callback final ocioso.
        let still = pill.notice || pill.clickable;
        let animating =
            (!still && (pill.recording || skin.pill_animates())) || entry_ms < skin.pill_entry_ms();
        if animating {
            s.frame(qh, s.clone());
            surf.frame_pending = true;
        }
        surf.bufs[i].buffer.attach_to(&s).map_err(io_error)?;
        s.commit();
        surf.dirty = animating;
        Ok(())
    }
    fn clear_thumbnails(&mut self) {
        if self
            .thumbnail_capture
            .as_ref()
            .is_some_and(WindowThumbs::has_open_streams)
        {
            self.thumbnail_barrier_needed = true;
        }
        self.thumbnail_capture = None;
        self.thumbnail_requested = None;
        self.thumbnail_frames.clear();
    }

    fn update_thumbnails(&mut self, ready: bool, qh: &QueueHandle<Self>) {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|s| s.mode == OpenMode::HeldThumbnails)
        else {
            return;
        };
        // Página nova ou escala/cartão diferentes: os quadros capturados não servem mais.
        let key = self.thumbnail_key(session);
        if self.thumbnail_requested.is_some_and(|req| req != key) {
            self.clear_thumbnails();
            return;
        }
        let Some(capture) = &mut self.thumbnail_capture else {
            return;
        };
        if Instant::now() >= capture.deadline() {
            if capture.has_open_streams() {
                self.thumbnail_barrier_needed = true;
            }
            self.thumbnail_capture = None;
            return;
        }
        let Some(protocol) = &self.thumbnail_protocol else {
            self.thumbnail_capture = None;
            return;
        };
        let received = capture.update(ready, protocol, qh);
        if !received.is_empty() {
            self.thumbnail_frames.extend(received);
            for surf in &mut self.surfs {
                surf.dirty = true;
            }
            if self.thumbnail_frames.len() == session.items().len() {
                tracing::debug!(
                    thumbnails = self.thumbnail_frames.len(),
                    page_ms = capture.elapsed().as_secs_f64() * 1000.0,
                    "página de miniaturas pronta"
                );
            }
        }
        if capture.failed() {
            // A thread de captura morreu: larga os streams e tira o fd do `poll` já.
            if capture.has_open_streams() {
                self.thumbnail_barrier_needed = true;
            }
            self.thumbnail_capture = None;
            integration_error(&self.tx, "captura de miniaturas indisponível");
            return;
        }
        if capture.done() {
            self.thumbnail_capture = None;
        }
    }

    /// Página e tamanho físico desejado das miniaturas: a chave da captura em andamento.
    fn thumbnail_key(&self, session: &Session) -> (usize, (usize, usize)) {
        let scale = self.surfs.first().map_or(self.last_scale, Surf::scale);
        let card_size = session
            .thumbnail_layout()
            .map_or((330.0, 206.0), ThumbnailLayout::max_focused_card_size);
        window_thumbs::capture_key(
            session.thumbnail_page,
            card_size,
            scale,
            session.items().len(),
        )
    }

    fn request_thumbnails(
        &mut self,
        display: &wayland_client::protocol::wl_display::WlDisplay,
        qh: &QueueHandle<Self>,
    ) {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|s| s.mode == OpenMode::HeldThumbnails)
        else {
            return;
        };
        let (page, max_size) = self.thumbnail_key(session);
        if session.center.is_none() || self.thumbnail_requested == Some((page, max_size)) {
            return;
        }
        let Some(protocol) = &self.thumbnail_protocol else {
            self.thumbnail_requested = Some((page, max_size));
            return;
        };
        if self.thumbnail_barrier.is_some() {
            return;
        }
        if self.thumbnail_barrier_needed {
            self.thumbnail_barrier_needed = false;
            self.thumbnail_barrier_gen += 1;
            let token = self.thumbnail_barrier_gen;
            self.thumbnail_barrier = Some(token);
            display.sync(qh, ThumbnailBarrier(token));
            return;
        }
        self.thumbnail_requested = Some((page, max_size));
        let started = WindowThumbs::start(
            protocol,
            qh,
            max_size,
            session
                .items()
                .iter()
                .enumerate()
                .filter_map(|(index, item)| match &item.action {
                    Some(Action::FocusWindow { id }) => Some((index, id.clone())),
                    _ => None,
                }),
        );
        match started {
            Ok(capture) => self.thumbnail_capture = capture,
            Err(error) => integration_error(
                &self.tx,
                format!("captura de miniaturas indisponível: {error}"),
            ),
        }
    }

    fn draw_thumbnails(&mut self, idx: usize, qh: &QueueHandle<Self>) -> io::Result<()> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        let Some(layout) = session.thumbnail_layout() else {
            return Ok(());
        };
        let surf = &mut self.surfs[idx];
        if !surf.configured {
            return Ok(());
        }
        let scale = surf.scale();
        self.last_scale = scale;
        let w = (surf.width as f32 * scale).ceil() as i32;
        let h = (surf.height as f32 * scale).ceil() as i32;
        if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
            return Err(io::Error::other("dimensões do overlay fora do limite"));
        }
        let native_rgba = self.shm.formats().contains(&wl_shm::Format::Abgr8888);
        let format = if native_rgba {
            wl_shm::Format::Abgr8888
        } else {
            wl_shm::Format::Argb8888
        };
        surf.ensure_buffers_with_format(&self.shm, w, h, 2, format)?;
        let Some(pool) = surf.pool.as_mut() else {
            return Ok(());
        };
        let Some(index) = (1..=surf.bufs.len())
            .map(|step| (surf.cur + step) % surf.bufs.len())
            .find(|&i| !surf.bufs[i].buffer.slot().has_active_buffers())
        else {
            return Ok(());
        };
        let Some(canvas) = surf.bufs[index].buffer.canvas(pool) else {
            return Ok(());
        };
        let icons: Vec<_> = session
            .items()
            .iter()
            .map(|item| {
                item.icon
                    .as_deref()
                    .and_then(|name| self.icons.lookup(name, thumbnail_icon_size(scale)))
            })
            .collect();
        let cards: Vec<_> = session
            .items()
            .iter()
            .zip(&icons)
            .enumerate()
            .map(|(index, (item, icon))| ThumbnailCard {
                title: &item.label,
                app: item.description.as_deref().unwrap_or_default(),
                image: self
                    .thumbnail_frames
                    .get(&index)
                    .map(tiny_skia::Pixmap::as_ref),
                icon: icon.as_deref(),
            })
            .collect();
        let selected = match session.selection() {
            Hit::Item(index) => Some(index),
            _ => None,
        };
        let mut pix = tiny_skia::PixmapMut::from_bytes(canvas, w as u32, h as u32)
            .ok_or_else(|| io::Error::other("buffer de miniaturas inválido"))?;
        let skin = self.skins.skin(Some(&session.level_theme));
        let close = toolbox_core::window_switcher::close_hint(self.pad_close);
        skin.render_window_thumbnails_with_hint(
            &mut pix,
            layout,
            scale,
            &cards,
            selected,
            (session.thumbnail_page, session.thumbnail_pages()),
            &close,
        );
        if !native_rgba {
            for [r, _, b, _] in canvas.as_chunks_mut::<4>().0 {
                std::mem::swap(r, b);
            }
        }
        let surface = surf.layer.wl_surface();
        if let Some(viewport) = &surf.viewport {
            surface.set_buffer_scale(1);
            viewport.set_destination(surf.width as i32, surf.height as i32);
        } else {
            surface.set_buffer_scale(scale as i32);
        }
        if !self.first_ring
            && let Some(presentation) = &self.presentation
        {
            presentation.feedback(surface, qh, (self.request_ns, true));
        }
        surface.damage_buffer(0, 0, w, h);
        surf.bufs[index]
            .buffer
            .attach_to(surface)
            .map_err(io_error)?;
        surface.commit();
        surf.cur = index;
        surf.dirty = false;
        Ok(())
    }

    fn draw_dirty(&mut self, qh: &QueueHandle<Self>) -> io::Result<()> {
        for idx in 0..self.surfs.len() {
            if self.surfs[idx].dirty && !self.surfs[idx].frame_pending {
                self.draw(idx, qh)?;
            }
        }
        Ok(())
    }
    fn draw(&mut self, idx: usize, qh: &QueueHandle<Self>) -> io::Result<()> {
        if self.session.as_ref().is_some_and(|session| {
            session.mode == OpenMode::HeldThumbnails && session.thumbnail_layout().is_some()
        }) {
            return self.draw_thumbnails(idx, qh);
        }
        let now = Instant::now();
        // A fusão que acabou (ou foi interrompida: troca seca, menu fechando) não pede mais
        // nada: o nível novo fica sozinho, e os buffers dela são soltos já.
        self.fusion.settle(self.session.as_mut(), now);
        // Tema do nível visível (o do menu aberto, ou o do que está fechando) e, durante a
        // fusão, o do nível anterior. Os dois índices são pedidos antes de usar.
        let level = match (self.session.as_ref(), self.closing.as_ref()) {
            (Some(s), _) => Some(s.level_theme.clone()),
            (None, Some(c)) => Some(c.session.level_theme.clone()),
            (None, None) => None,
        };
        let from_theme = self
            .session
            .as_ref()
            .and_then(|s| s.fusion.as_ref())
            .map(|f| f.from.theme.clone());
        let from_index = from_theme.map(|t| self.skins.index(Some(&t)));
        let level_index = self.skins.index(level.as_deref());
        // Destaque por item, por cima do tema de cada nível.
        let visible = match (self.session.as_ref(), self.closing.as_ref()) {
            (Some(s), _) => Some(highlights(s.items())),
            (None, Some(c)) => Some(highlights(c.session.items())),
            (None, None) => None,
        };
        if let Some(h) = visible {
            self.skins.get_mut(level_index).set_highlights(&h);
        }
        // Tema próprio de cada pílula, por cima do tema do nível (e do nível de onde a fusão
        // vem).
        let items = match (self.session.as_ref(), self.closing.as_ref()) {
            (Some(s), _) => Some(s.items()),
            (None, Some(c)) => Some(c.session.items()),
            (None, None) => None,
        };
        if let Some(items) = items {
            let looks = self.skins.item_looks(items);
            self.skins.get_mut(level_index).set_item_looks(&looks);
            let badges: Vec<Option<String>> = items
                .iter()
                .map(toolbox_core::window_switcher::window_count_badge)
                .collect();
            self.skins.get_mut(level_index).set_item_badges(&badges);
        }
        if let (Some(i), Some(f)) = (
            from_index,
            self.session.as_ref().and_then(|s| s.fusion.as_ref()),
        ) {
            let h = highlights(
                self.session
                    .as_ref()
                    .map(|s| s.items_at(&f.from.path))
                    .unwrap_or_default(),
            );
            self.skins.get_mut(i).set_highlights(&h);
            let from = self
                .session
                .as_ref()
                .map(|s| s.items_at(&f.from.path))
                .unwrap_or_default();
            let looks = self.skins.item_looks(from);
            self.skins.get_mut(i).set_item_looks(&looks);
            let badges: Vec<Option<String>> = from
                .iter()
                .map(toolbox_core::window_switcher::window_count_badge)
                .collect();
            self.skins.get_mut(i).set_item_badges(&badges);
        }
        if let Some(session) = self.session.as_mut() {
            let skin = self.skins.get(level_index);
            let px = skin.icon_px(&layout(session.items().len(), self.surfs[idx].scale()));
            let pulse_total = skin.pulse_ms();
            session.prepare_glyphs(skin.theme(), &self.skins, px);
            session.track_focus(now);
            let pulse = session.active_pulse(now, pulse_total);
            if pulse.is_none() {
                session.pulse = None;
            }
            self.skins.get_mut(level_index).set_pulse(pulse);
        } else {
            self.skins.get_mut(level_index).set_pulse(None);
        }
        let fusing = self
            .session
            .as_ref()
            .and_then(|s| s.fusion_look(now))
            .is_some();
        // Durante a fusão, nada de descrição: o foco do nível anterior já saiu.
        let hint_ready = self.prepare_switcher_hint(idx).is_some();
        let description = if !fusing && self.prepare_description(idx).is_some() {
            self.description.as_ref()
        } else {
            None
        };
        let switcher_hint = if hint_ready {
            self.switcher_hint.as_ref()
        } else {
            None
        };
        // Na fusão, o fundo de cada tema vai à parte: ele se mistura sem escala, e as formas
        // por cima (como as camadas do canvas).
        self.skins.get_mut(level_index).set_backdrop_apart(fusing);
        if let Some(i) = from_index {
            self.skins.get_mut(i).set_backdrop_apart(fusing);
        }
        let skin = self.skins.get(level_index);
        let from_skin = from_index.map(|i| self.skins.get(i));
        // Menu aberto, ou o que está fechando (congelado no estado em que fechou).
        let (session, frame) = match (self.session.as_ref(), self.closing.as_ref()) {
            (Some(session), _) => (session, menu_frame(session, None, now)),
            (None, Some(c)) => (&c.session, menu_frame(&c.session, Some(c), now)),
            (None, None) => return Ok(()),
        };
        let fusion = session.fusion_look(now);
        let fusion_since = session.fusion.as_ref().map(|f| f.since);
        let closing_ms = frame.closing_ms;
        let surf = &mut self.surfs[idx];
        if !surf.configured {
            return Ok(());
        }
        let scale = surf.scale();
        let w = (surf.width as f32 * scale).ceil() as i32;
        let h = (surf.height as f32 * scale).ceil() as i32;
        if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
            return Err(io::Error::other("dimensões do overlay fora do limite"));
        }
        self.last_scale = scale;
        let center = session.center;
        let s = surf.layer.wl_surface().clone();
        if let Some(v) = &surf.viewport {
            s.set_buffer_scale(1);
            v.set_destination(surf.width as i32, surf.height as i32);
        } else {
            s.set_buffer_scale(scale as i32);
        }
        let Some((cx, cy)) = center else {
            // Sondagem: só precisa mapear a surface para receber `enter`. Com
            // viewport basta um buffer 1×1 esticado; sem ele, um buffer cheio
            // (memória nunca tocada, portanto não residente).
            let (pw, ph) = if surf.viewport.is_some() {
                (1, 1)
            } else {
                (w, h)
            };
            surf.ensure_buffers(&self.shm, pw, ph, 1)?;
            if let Some(p) = &self.presentation {
                p.feedback(&s, qh, (self.request_ns, false));
            }
            if let Some(buf) = surf.bufs.first()
                && !buf.buffer.slot().has_active_buffers()
            {
                s.damage_buffer(0, 0, pw, ph);
                buf.buffer.attach_to(&s).map_err(io_error)?;
            }
            s.commit();
            surf.dirty = false;
            return Ok(());
        };
        // O tema diz se o quadro ainda muda com o tempo (abertura, foco, loop, fechamento,
        // seleção). Enquanto muda, cada frame callback traz um quadro novo; depois, só
        // eventos redesenham (e, no fechamento, a surface some).
        let elapsed_ms = closing_ms.unwrap_or(frame.since_open_ms);
        let geometry = layout(session.items().len(), scale);
        let side = (geometry.center.0 * 2.0).ceil() as u32;
        let tile = ensure_tile(&mut self.tile, side)?;
        let px = skin.icon_px(&geometry);
        let loaded = level_icons(session, &session.path, px, &mut self.icons);
        let icon_refs: Vec<Option<&RadialIcon>> = loaded.iter().map(|i| i.as_deref()).collect();
        surf.ensure_buffers(&self.shm, w, h, 2)?;
        let origin = tile_origin((cx, cy), scale, &geometry);
        let selected = match session.selection() {
            Hit::Item(i) => Some(i),
            _ => None,
        };
        let labels: Vec<&str> = session.items().iter().map(|i| i.label.as_str()).collect();
        let back = (!session.path.is_empty()).then(|| session.back_hovered());
        skin.render_menu_frame(
            &mut tile.as_mut(),
            &geometry,
            &labels,
            &icon_refs,
            selected,
            back,
            frame,
        );
        // Fusão: o nível anterior, no tema dele, se dissolve enquanto este aparece. Os dois
        // vão para um quadro só, do tamanho dos dois tiles juntos (com folga para a escala de
        // entrada), que é o que vai para o buffer.
        let fused = match (fusion, from_skin) {
            (Some((look, from)), Some(from_skin)) if closing_ms.is_none() => {
                let items = session.items_at(&from.path);
                let old_geometry = layout(items.len(), scale);
                let old_side = (old_geometry.center.0 * 2.0).ceil() as u32;
                let buffers = &mut self.fusion;
                // Parados durante a fusão: o nível anterior (sem foco, com a abertura congelada
                // na saída) e os dois fundos são desenhados só no primeiro quadro dela.
                let key = fusion_since.map(|since| (since, scale.to_bits()));
                if key.is_none() || buffers.drawn_for != key {
                    let old_tile = ensure_tile(&mut buffers.old_body, old_side)?;
                    let old_px = from_skin.icon_px(&old_geometry);
                    let old_loaded = level_icons(session, &from.path, old_px, &mut self.icons);
                    let old_refs: Vec<Option<&RadialIcon>> =
                        old_loaded.iter().map(|i| i.as_deref()).collect();
                    let old_labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
                    from_skin.render_menu_frame(
                        &mut old_tile.as_mut(),
                        &old_geometry,
                        &old_labels,
                        &old_refs,
                        None,
                        (!from.path.is_empty()).then_some(false),
                        MenuFrame {
                            since_open_ms: from.open_ms,
                            ..MenuFrame::default()
                        },
                    );
                    let old_backdrop = ensure_tile(&mut buffers.old_backdrop, old_side)?;
                    buffers.old_has_backdrop =
                        from_skin.render_backdrop(&mut old_backdrop.as_mut(), &old_geometry);
                    let new_backdrop = ensure_tile(&mut buffers.new_backdrop, side)?;
                    buffers.new_has_backdrop =
                        skin.render_backdrop(&mut new_backdrop.as_mut(), &geometry);
                    buffers.old_blur.clear();
                    buffers.new_blur.clear();
                    buffers.drawn_for = key;
                }
                let old_origin = tile_origin(from.center.unwrap_or((cx, cy)), scale, &old_geometry);
                // Folga para o nível novo, que entra 12% maior.
                let pad = (side as f32 * 0.07).ceil() as i32;
                let union = Rect {
                    x: origin.0 - pad,
                    y: origin.1 - pad,
                    w: side as i32 + 2 * pad,
                    h: side as i32 + 2 * pad,
                }
                .union(Rect {
                    x: old_origin.0,
                    y: old_origin.1,
                    w: old_side as i32,
                    h: old_side as i32,
                });
                let FusionBuffers {
                    old_body,
                    old_backdrop,
                    new_backdrop,
                    old_has_backdrop,
                    new_has_backdrop,
                    old_blur,
                    new_blur,
                    canvas,
                    scratch,
                    ..
                } = buffers;
                let (Some(old_body), Some(old_backdrop), Some(new_backdrop)) = (
                    old_body.as_ref(),
                    old_backdrop.as_ref(),
                    new_backdrop.as_ref(),
                ) else {
                    return Err(io::Error::other("buffers da fusão ausentes"));
                };
                let canvas = ensure_canvas(canvas, union.w as u32, union.h as u32)?;
                compose_fusion(
                    &mut canvas.as_mut(),
                    FusionLevel {
                        backdrop: old_has_backdrop.then(|| old_backdrop.as_ref()),
                        body: old_blur.body(old_body.as_ref(), look.out_blur, scale),
                        size: (old_side, old_side),
                        origin: (old_origin.0 - union.x, old_origin.1 - union.y),
                    },
                    FusionLevel {
                        backdrop: new_has_backdrop.then(|| new_backdrop.as_ref()),
                        body: new_blur.body(tile.as_ref(), look.in_blur, scale),
                        size: (side, side),
                        origin: (origin.0 - union.x, origin.1 - union.y),
                    },
                    &look,
                    scratch,
                );
                Some(union)
            }
            _ => None,
        };
        // O que vai para o buffer: o tile do menu ou, na fusão, o quadro composto.
        let (source, stride, source_origin) = match (fused, self.fusion.canvas.as_ref()) {
            (Some(u), Some(c)) => (c.data(), u.w, (u.x, u.y)),
            _ => (tile.data(), side as i32, origin),
        };
        let rect = match fused {
            Some(u) => u.clip(w, h),
            None => Rect {
                x: origin.0,
                y: origin.1,
                w: side as i32,
                h: side as i32,
            }
            .clip(w, h),
        };
        // A descrição sai do lado de fora do item em foco, empurrada para dentro da tela.
        let place = description.zip(selected).and_then(|(d, i)| {
            let size = (f64::from(d.size.0), f64::from(d.size.1));
            let (ox, oy) =
                description_offset(session.items().len(), i, (d.size.0 as f32, d.size.1 as f32));
            let bounds = Some((f64::from(surf.width), f64::from(surf.height)));
            let (x, y) = fit_box((cx + f64::from(ox), cy + f64::from(oy)), size, bounds);
            let origin = (
                (x * f64::from(scale)).round() as i32,
                (y * f64::from(scale)).round() as i32,
            );
            let rect = Rect {
                x: origin.0,
                y: origin.1,
                w: d.pixmap.width() as i32,
                h: d.pixmap.height() as i32,
            }
            .clip(w, h)?;
            Some((d, origin, rect, (x, y, size.0, size.1)))
        });
        // A dica de fechar do seletor radial fica embaixo do anel, fora do caminho da descrição.
        let hint_place = switcher_hint.and_then(|d| {
            let size = (f64::from(d.size.0), f64::from(d.size.1));
            let bounds = Some((f64::from(surf.width), f64::from(surf.height)));
            let (x, y) = hint_origin((cx, cy), size, place.as_ref().map(|p| p.3), bounds);
            let origin = (
                (x * f64::from(scale)).round() as i32,
                (y * f64::from(scale)).round() as i32,
            );
            let rect = Rect {
                x: origin.0,
                y: origin.1,
                w: d.pixmap.width() as i32,
                h: d.pixmap.height() as i32,
            }
            .clip(w, h)?;
            Some((d, origin, rect))
        });
        let drawn = [
            place.as_ref().map(|p| p.2),
            hint_place.as_ref().map(|p| p.2),
        ]
        .into_iter()
        .flatten()
        .fold(rect, |acc, b| Some(acc.map_or(b, |a| a.union(b))));
        // Escolhe o próximo buffer que o compositor já devolveu; se nenhum
        // estiver livre, tenta de novo quando o `release` acordar o laço.
        let n = surf.bufs.len();
        let Some(pool) = surf.pool.as_mut() else {
            return Ok(());
        };
        let mut picked = None;
        for k in 1..=n {
            let i = (surf.cur + k) % n;
            let buf = &mut surf.bufs[i];
            let Some(canvas) = buf.buffer.canvas(pool) else {
                continue;
            };
            if let Some(old) = buf.last {
                clear_rect(canvas, w, old);
            }
            if let Some(rect) = rect {
                blit_tile(source, stride, source_origin, canvas, w, rect);
            }
            if let Some((d, at, r, _)) = &place {
                blit_over(d.pixmap.data(), d.pixmap.width() as i32, *at, canvas, w, *r);
            }
            if let Some((d, at, r)) = &hint_place {
                blit_over(d.pixmap.data(), d.pixmap.width() as i32, *at, canvas, w, *r);
            }
            buf.last = drawn;
            picked = Some(i);
            break;
        }
        let Some(i) = picked else {
            return Ok(());
        };
        surf.cur = i;
        let damage = if surf.need_full {
            Some(Rect { x: 0, y: 0, w, h })
        } else {
            match (surf.committed, drawn) {
                (Some(a), Some(b)) => Some(a.union(b)),
                (a, b) => a.or(b),
            }
        };
        surf.need_full = false;
        surf.committed = drawn;
        if let Some(d) = damage {
            s.damage_buffer(d.x, d.y, d.w, d.h);
        }
        // O quadro final já está pronto: não acordar o laço depois do fim da animação. A
        // fusão pede quadros só enquanto dura.
        let focus_icon = selected.and_then(|i| icon_refs.get(i).copied().flatten());
        let animating = fused.is_some()
            || skin.menu_animating(session.items().len(), selected, focus_icon, &frame);
        if animating && !surf.frame_pending {
            s.frame(qh, s.clone());
            surf.frame_pending = true;
        }
        // Limiar do 1º quadro do anel: 2% da abertura padrão (o adiantamento já passa dele).
        if !self.first_ring
            && closing_ms.is_none()
            && elapsed_ms >= 0.02 * toolbox_radial::OPEN_ANIMATION_MS as f32
            && let Some(p) = &self.presentation
        {
            p.feedback(&s, qh, (self.request_ns, true));
        }
        surf.bufs[i].buffer.attach_to(&s).map_err(io_error)?;
        s.commit();
        surf.dirty = animating;
        Ok(())
    }
}

/// Buffers exclusivos da fusão entre temas: existem só enquanto ela dura e são soltos quando
/// ela acaba, é interrompida (troca seca, menu fechando) ou o overlay fecha.
#[derive(Debug, Default)]
struct FusionBuffers {
    /// O nível anterior sem o fundo, parado durante a fusão.
    old_body: Option<tiny_skia::Pixmap>,
    /// Os fundos dos dois temas (o novo, no tamanho do tile do nível novo).
    old_backdrop: Option<tiny_skia::Pixmap>,
    new_backdrop: Option<tiny_skia::Pixmap>,
    old_has_backdrop: bool,
    new_has_backdrop: bool,
    /// Que fusão (o começo) e em que escala os buffers parados mostram.
    drawn_for: Option<(Instant, u32)>,
    /// Degraus de desfoque de cada lado.
    old_blur: FusionBlur,
    new_blur: FusionBlur,
    /// O quadro composto, que vai para o buffer da surface.
    canvas: Option<tiny_skia::Pixmap>,
    scratch: FusionScratch,
}

impl FusionBuffers {
    /// Se algum buffer está alocado.
    fn held(&self) -> bool {
        self.old_body.is_some()
            || self.old_backdrop.is_some()
            || self.new_backdrop.is_some()
            || self.canvas.is_some()
            || !self.old_blur.is_empty()
            || !self.new_blur.is_empty()
    }

    /// Solta tudo. `true` se havia algo.
    fn release(&mut self) -> bool {
        let held = self.held();
        *self = Self::default();
        held
    }

    /// Antes de cada quadro: encerra a fusão da sessão que já acabou e, sem fusão viva (acabou,
    /// foi trocada pela troca seca, ou o menu está fechando: `session` vazia), solta os buffers.
    fn settle(&mut self, session: Option<&mut Session>, now: Instant) {
        let alive = match session {
            Some(s) if s.fusion.is_some() && s.fusion_look(now).is_none() => {
                s.fusion = None;
                false
            }
            Some(s) => s.fusion.is_some(),
            None => false,
        };
        if !alive && self.release() {
            tracing::debug!("fusão encerrada e buffers dela liberados");
        }
    }
}

/// Tile quadrado de lado `side` em `slot`, reaproveitado se já tiver esse tamanho.
fn ensure_tile(
    slot: &mut Option<tiny_skia::Pixmap>,
    side: u32,
) -> io::Result<&mut tiny_skia::Pixmap> {
    ensure_canvas(slot, side, side)
}

/// Quadro de `w`×`h` em `slot`, reaproveitado se já tiver esse tamanho.
fn ensure_canvas(
    slot: &mut Option<tiny_skia::Pixmap>,
    w: u32,
    h: u32,
) -> io::Result<&mut tiny_skia::Pixmap> {
    if slot
        .as_ref()
        .is_none_or(|t| t.width() != w || t.height() != h)
    {
        *slot = Some(
            tiny_skia::Pixmap::new(w, h)
                .ok_or_else(|| io::Error::other("falha ao alocar tile radial"))?,
        );
    }
    slot.as_mut()
        .ok_or_else(|| io::Error::other("falha ao alocar tile radial"))
}

/// Canto do tile do menu centrado em `center` (px lógicos), em pixels do buffer.
fn tile_origin(
    center: (f64, f64),
    scale: f32,
    geometry: &toolbox_radial::RadialLayout,
) -> (i32, i32) {
    (
        (center.0 * f64::from(scale) - f64::from(geometry.center.0)).round() as i32,
        (center.1 * f64::from(scale) - f64::from(geometry.center.1)).round() as i32,
    )
}

/// Ícones dos itens do nível `path` em `px`: o glyph do tema já resolvido para esse nível ou,
/// sem ele, o do sistema que a thread de ícones já carregou.
fn level_icons(
    session: &Session,
    path: &[usize],
    px: u32,
    icons: &mut IconLoader,
) -> Vec<Option<Arc<RadialIcon>>> {
    session
        .items_at(path)
        .iter()
        .enumerate()
        .map(|(index, i)| {
            i.icon.as_deref().and_then(|name| {
                let glyph = session
                    .glyphs
                    .iter()
                    .find_map(|((at, item_index, size), glyph)| {
                        (at == path && *item_index == index && *size == px).then_some(glyph)
                    })
                    .cloned()
                    .flatten();
                glyph.or_else(|| icons.lookup(name, px))
            })
        })
        .collect()
}
impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        n: i32,
    ) {
        let fractional = self.fm.is_some();
        let surf = if self.is_pill(surface) {
            self.pill.as_mut().map(|p| &mut p.surf)
        } else {
            self.find(surface).map(|idx| &mut self.surfs[idx])
        };
        let Some(surf) = surf else {
            return;
        };
        if !fractional || surf.viewport.is_none() {
            surf.scale120 = n.max(1) as u32 * 120;
            surf.dirty = true;
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(idx) = self.find(surface) {
            self.surfs[idx].frame_pending = false;
        } else if let Some(pill) = self
            .pill
            .as_mut()
            .filter(|p| p.surf.layer.wl_surface() == surface)
        {
            pill.surf.frame_pending = false;
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        tracing::debug!(output=?self.output_state.info(output).and_then(|i|i.name),"saída do overlay");
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}
impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if self.is_pill(layer.wl_surface()) {
            // Só volta com um trabalho novo: recriar agora faria um laço com o compositor.
            self.hide_pill();
            self.pill_blocked = true;
            return;
        }
        let Some(idx) = self.find(layer.wl_surface()) else {
            return;
        };
        if self.surfs.len() == 1 || self.session.as_ref().is_some_and(|s| s.center.is_some()) {
            self.finish_now(Some(MenuOutcome::Cancelled));
        } else {
            self.surfs.swap_remove(idx).destroy();
        }
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(pill) = self
            .pill
            .as_mut()
            .filter(|p| p.surf.layer.wl_surface() == layer.wl_surface())
        {
            let (w, h) = c.new_size;
            if w == 0 || h == 0 || w > 4096 || h > 1024 {
                integration_error(&self.tx, "configure inválido da pílula");
                self.hide_pill();
                self.pill_blocked = true;
                return;
            }
            let surf = &mut pill.surf;
            surf.width = w;
            surf.height = h;
            surf.configured = true;
            surf.dirty = true;
            return;
        }
        let Some(idx) = self.find(layer.wl_surface()) else {
            return;
        };
        let (w, h) = c.new_size;
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            self.abort("configure inválido do compositor");
            return;
        }
        let surf = &mut self.surfs[idx];
        surf.width = w;
        surf.height = h;
        surf.configured = true;
        surf.dirty = true;
        if let Some(session) = self.session.as_mut()
            && session.mode == OpenMode::HeldThumbnails
            && session.center.is_some()
        {
            session.bounds = Some((f64::from(w), f64::from(h)));
            session.center = Some((f64::from(w) / 2.0, f64::from(h) / 2.0));
        }
        if self.session.as_ref().is_some_and(|s| s.center.is_none()) {
            self.deadline = Some(Instant::now() + ENTER_DEADLINE);
        }
    }
}
impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            if let PointerEventKind::Enter { serial } = e.kind
                && let Some(device) = &self.cursor_device
            {
                device.set_shape(serial, Shape::Default);
            }
            if self.is_pill(&e.surface) {
                if let PointerEventKind::Press { button: 0x110, .. } = e.kind
                    && let Some(pill) = &self.pill
                    && pill.clickable
                {
                    let outcome = pill_click(e.position.0, f64::from(pill.surf.width));
                    self.pill_ops.click(pill.id, outcome);
                    // O laço sincroniza a pílula depois dos eventos.
                    self.hide_pill();
                }
                continue;
            }
            let Some(idx) = self.find(&e.surface) else {
                continue;
            };
            let bounds = self.surfs.get(idx).and_then(|surf| {
                (surf.configured && surf.width > 0 && surf.height > 0)
                    .then_some((f64::from(surf.width), f64::from(surf.height)))
            });
            let Some(session) = self.session.as_mut() else {
                continue;
            };
            if session.center.is_none() {
                session.bounds = bounds;
            }
            let entered = matches!(e.kind, PointerEventKind::Enter { .. });
            // O modo do teclado só muda na primeira entrada da sessão: uma reentrada (janela
            // em tela cheia que mudou no meio) não rebaixa Exclusive para None sem soltar
            // o `MENU_KEYBOARD`.
            let first_entry = entered && session.center.is_none();
            let old_depth = session.path.len();
            let old_page = session.thumbnail_page;
            let decision = match e.kind {
                PointerEventKind::Enter { .. } => {
                    tracing::debug!("ponteiro entrou na surface nova");
                    session.enter(e.position)
                }
                PointerEventKind::Motion { .. } => session.motion(e.position),
                PointerEventKind::Leave { .. } => session.leave(),
                PointerEventKind::Press { button, .. } => {
                    session.cursor = Some(e.position);
                    session.click(button)
                }
                PointerEventKind::Axis { vertical, .. } => {
                    session.wheel(vertical.discrete, vertical.absolute)
                }
                _ => Decision::None,
            };
            let depth_changed = self
                .session
                .as_ref()
                .is_some_and(|s| s.path.len() != old_depth || s.thumbnail_page != old_page);
            if entered {
                if self.session.as_ref().is_some_and(|s| s.center.is_some()) {
                    self.deadline = None;
                }
                if self.surfs.len() > 1 {
                    self.keep_only(idx);
                }
            }
            if first_entry {
                // O menu do controle nunca pede o teclado (nem fora da tela cheia).
                let pad = self.session.as_ref().is_some_and(|s| s.pad);
                let mode = keyboard_interactivity_for(
                    self.session.is_some(),
                    true,
                    self.fullscreen || pad,
                );
                if let Some(surf) = self.surfs.first() {
                    surf.layer.set_keyboard_interactivity(mode);
                    surf.layer.commit();
                    if mode == KeyboardInteractivity::Exclusive {
                        // Antes de qualquer escolha: quem for colar já encontra marcado.
                        MENU_KEYBOARD.hold();
                    }
                }
            }
            if depth_changed {
                self.preload_icons();
            }
            self.decide(decision);
        }
    }
}
impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        if self.session.is_some() {
            MENU_KEYBOARD.hold();
        }
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.modifiers = Modifiers::default();
        // O compositor já passou o teclado adiante.
        MENU_KEYBOARD.release();
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        // Nenhuma tecla vai para o log; com o menu fechado, nada acontece.
        let decision = match (
            self.session.as_mut(),
            menu_key_from_event(&event, &self.modifiers),
        ) {
            (Some(session), Some(key)) => session.key_press(key),
            _ => Decision::None,
        };
        self.decide(decision);
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: RepeatInfo,
    ) {
    }
}
impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if self.last_output.as_ref() == Some(&output) {
            self.last_output = None;
        }
        if self
            .last_choice
            .as_ref()
            .is_some_and(|c| c.output.as_ref() == Some(&output))
        {
            self.last_choice = None;
        }
        self.pill_ops.forget_output(&output);
        if self
            .pill
            .as_ref()
            .is_some_and(|p| p.surf.output.as_ref() == Some(&output))
        {
            self.hide_pill();
            self.pill_blocked = true;
        }
        // A saída sumiu: nada de animação nela.
        if self.session.is_some() || self.closing.is_some() {
            self.finish_now(Some(MenuOutcome::Cancelled));
        }
    }
}
impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        c: Capability,
    ) {
        if c == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => {
                    self.cursor_device = self
                        .cursor_shapes
                        .as_ref()
                        .map(|shapes| shapes.get_shape_device(&p, qh));
                    self.pointer = Some(p);
                }
                Err(e) => self.abort(e),
            }
        }
        if c == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => self.abort(e),
            }
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        c: Capability,
    ) {
        if c == Capability::Pointer {
            if let Some(device) = self.cursor_device.take() {
                device.destroy();
            }
            if let Some(p) = self.pointer.take() {
                p.release();
            }
            self.finish(Some(MenuOutcome::Cancelled));
        }
        if c == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
            self.modifiers = Modifiers::default();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}
fn thumbnail_icon_size(scale: f32) -> u32 {
    (128.0 * scale).ceil().clamp(32.0, 384.0) as u32
}

impl Dispatch<ZkdeScreencastUnstableV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &ZkdeScreencastUnstableV1,
        _: <ZkdeScreencastUnstableV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<capture_stream::ZkdeScreencastStreamUnstableV1, usize> for App {
    fn event(
        state: &mut Self,
        stream: &capture_stream::ZkdeScreencastStreamUnstableV1,
        event: capture_stream::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let node = match event {
            capture_stream::Event::Created { node } => Some(node),
            capture_stream::Event::Failed { .. } | capture_stream::Event::Closed => None,
            _ => return,
        };
        if let Some(capture) = &mut state.thumbnail_capture {
            capture.wayland_event(stream, *index, node);
        }
    }
}

impl Dispatch<fmanager::WpFractionalScaleManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &fmanager::WpFractionalScaleManagerV1,
        _: fmanager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<fscale::WpFractionalScaleV1, ()> for App {
    fn event(
        s: &mut Self,
        proxy: &fscale::WpFractionalScaleV1,
        e: fscale::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(surf) = s
            .surfs
            .iter_mut()
            .chain(s.pill.as_mut().map(|p| &mut p.surf))
            .find(|x| x.fs.as_ref() == Some(proxy))
        else {
            return;
        };
        if let fscale::Event::PreferredScale { scale } = e {
            surf.scale120 = scale.clamp(1, 960);
            surf.dirty = true;
        }
    }
}
impl Dispatch<wp_viewporter::WpViewporter, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_viewporter::WpViewporter,
        _: wp_viewporter::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wp_viewport::WpViewport, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_viewport::WpViewport,
        _: wp_viewport::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wp_presentation::WpPresentation, ()> for App {
    fn event(
        s: &mut Self,
        _: &wp_presentation::WpPresentation,
        e: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = e {
            s.clock = clk_id;
        }
    }
}
impl Dispatch<feedback::WpPresentationFeedback, (u64, bool)> for App {
    fn event(
        state: &mut Self,
        _: &feedback::WpPresentationFeedback,
        e: feedback::Event,
        data: &(u64, bool),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let feedback::Event::Presented {
            tv_sec_hi,
            tv_sec_lo,
            tv_nsec,
            ..
        } = e
        {
            if data.0 != state.request_ns || (data.1 && state.first_ring) {
                return;
            }
            if data.1 {
                state.first_ring = true;
            }
            let now =
                (((tv_sec_hi as u64) << 32) | tv_sec_lo as u64) * 1_000_000_000 + tv_nsec as u64;
            tracing::info!(
                first_frame_ms = now.saturating_sub(data.0) as f64 / 1e6,
                ring = data.1,
                "primeiro frame apresentado"
            );
        }
    }
}
/// Volta do `wl_display.sync` após fechar streams de captura de uma página anterior:
/// garante que o KWin já processou os `close` antes de abrir a próxima página.
struct ThumbnailBarrier(u64);

impl Dispatch<wl_callback::WlCallback, ThumbnailBarrier> for App {
    fn event(
        app: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        barrier: &ThumbnailBarrier,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. })
            && app.thumbnail_barrier == Some(barrier.0)
        {
            app.thumbnail_barrier = None;
        }
    }
}

/// Volta do `wl_display.sync` pedido depois de destruir a surface do menu: o compositor já
/// processou a destruição, e o teclado não é mais dele (a surface destruída não recebe `leave`).
struct FocusSync;

struct ReleaseKeyboardOnDrop;

impl Drop for ReleaseKeyboardOnDrop {
    fn drop(&mut self) {
        MENU_KEYBOARD.release();
    }
}

impl Dispatch<wl_callback::WlCallback, FocusSync> for App {
    fn event(
        app: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &FocusSync,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. })
            && app.session.is_none()
            && app.surfs.is_empty()
        {
            MENU_KEYBOARD.release();
        }
    }
}

delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_pointer!(App);
delegate_keyboard!(App);
delegate_layer!(App);
delegate_registry!(App);
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

/// Exemplo: `timeout 15 cargo run -p toolbox-linux --features overlay-example --example overlay -- --duration 3`.
/// A mesma unidade é binário de exemplo e módulo de biblioteca; a função não é usada na biblioteca.
#[cfg(feature = "overlay-example")]
#[allow(dead_code)] // Cargo compila este fonte tanto como módulo quanto como raiz do exemplo.
fn main() -> io::Result<()> {
    use std::time::Duration;
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .init();
    let args: Vec<String> = std::env::args().collect();
    let seconds = args
        .windows(2)
        .find(|a| a[0] == "--duration")
        .and_then(|a| a[1].parse::<u64>().ok())
        .unwrap_or(3)
        .clamp(1, 8);
    let cycles = args
        .windows(2)
        .find(|a| a[0] == "--cycles")
        .and_then(|a| a[1].parse::<u32>().ok())
        .unwrap_or(3)
        .clamp(1, 10);
    // `--theme NOME`: um dos temas prontos (sem ele, o padrão).
    let theme = args.windows(2).find(|a| a[0] == "--theme").map(|a| {
        toolbox_radial::builtin_catalog()
            .resolve_or_default(&a[1])
            .0
    });
    let (tx, rx) = mpsc::channel();
    let overlay = OverlayHandle::spawn(tx)?;
    if let Some(theme) = &theme {
        overlay.set_theme(theme, MotionSettings::default());
    }
    for cycle in 0..cycles {
        overlay.open(
            toolbox_core::config::default_menu(),
            OpenMode::Click,
            None,
            u64::from(cycle) + 1,
        );
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < deadline {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(DaemonEvent::IntegrationError { message, .. }) => {
                    return Err(io::Error::other(message));
                }
                Ok(DaemonEvent::Menu { .. }) => break,
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(_) => return Err(io::Error::other("canal de eventos encerrado")),
            }
        }
        overlay.close();
        let _ = rx.recv_timeout(Duration::from_millis(200));
        thread::sleep(Duration::from_millis(300));
        if let Ok(status) = std::fs::read_to_string("/proc/self/status")
            && let Some(rss) = status.lines().find(|s| s.starts_with("VmRSS:"))
        {
            tracing::info!(cycle,%rss,"RSS com overlay fechado");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Menu só de folhas: os testes não dependem do conteúdo do menu padrão.
    fn test_menu() -> Menu {
        let leaf = |label: &str| MenuItem {
            label: label.into(),
            icon: None,
            action: Some(toolbox_core::Action::Keys {
                combo: "ctrl+c".into(),
            }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        };
        Menu {
            items: ["Um", "Dois", "Três", "Quatro"].map(leaf).to_vec(),
        }
    }
    /// Raiz com a gaveta 0 em `cyberpunk` (uma folha e a subgaveta "Mais", sem tema, com uma
    /// sub-subgaveta em `bauhaus`), a gaveta 1 sem tema e uma folha.
    fn themed_menu() -> Menu {
        let leaf = test_menu().items[0].clone();
        let drawer = |label: &str, theme: Option<&str>, items: Vec<MenuItem>| MenuItem {
            label: label.into(),
            icon: None,
            action: None,
            items,
            description: None,
            theme: theme.map(str::to_owned),
            highlight: None,
            key: None,
            pad_button: None,
        };
        let deep = drawer("Fundo", Some("bauhaus"), vec![leaf.clone()]);
        let more = drawer("Mais", None, vec![leaf.clone(), deep]);
        Menu {
            items: vec![
                drawer("Neon", Some("cyberpunk"), vec![leaf.clone(), more]),
                drawer("Simples", None, vec![leaf.clone(), leaf.clone()]),
                leaf,
            ],
        }
    }
    fn themed_session(root: &str) -> Session {
        let mut s = Session::with_theme(themed_menu(), OpenMode::Click, root.into());
        s.enter((400.0, 400.0));
        s
    }
    /// Entra (ou volta) e resolve o tema, com fusões de 360 ms; devolve o tema que a fusão
    /// pediu (`None`: o tema não mudou).
    fn settle(s: &mut Session) -> Option<String> {
        let mut asked = None;
        s.settle_level(Instant::now(), |t| {
            asked = Some(t.to_owned());
            360.0
        });
        asked
    }
    #[test]
    fn poll_never_spins_with_a_zero_timeout_once_the_pointer_is_inside() {
        let now = Instant::now();
        let past = Some(now - Duration::from_millis(5));
        let entered = pending_enter_deadline(past, true);
        assert_eq!(entered, None);
        assert_eq!(
            poll_timeout_ms(entered, now),
            -1,
            "ponteiro dentro: sem prazo"
        );
        // Antes de entrar o prazo continua valendo.
        let waiting = pending_enter_deadline(past, false);
        assert_eq!(poll_timeout_ms(waiting, now), 0);
    }
    #[test]
    fn game_enter_deadline_only_expires_while_the_pointer_has_not_entered() {
        let now = Instant::now();
        let past = Some(now - Duration::from_millis(1));
        assert!(
            enter_timed_out(past, false, now),
            "ninguém recebeu o ponteiro"
        );
        // Com um monitor só não há `keep_only`: o prazo armado no configure continua lá.
        assert!(!enter_timed_out(past, true, now), "o ponteiro já entrou");
        assert!(!enter_timed_out(None, false, now));
        assert!(!enter_timed_out(Some(now + ENTER_DEADLINE), false, now));
    }
    #[test]
    fn entrar_e_voltar_resolve_o_tema_de_cada_nivel_e_funde() {
        let mut s = themed_session("jellykit");
        assert_eq!(s.level_theme, "jellykit");
        // Entra na gaveta em cyberpunk: fusão vinda da raiz em jellykit.
        assert_eq!(s.choose(0), Decision::Changed);
        assert_eq!(settle(&mut s).as_deref(), Some("cyberpunk"));
        assert_eq!(s.level_theme, "cyberpunk");
        let f = s.fusion.as_ref().expect("fusão");
        assert_eq!(f.from.theme, "jellykit");
        assert!(f.from.path.is_empty());
        assert_eq!(f.ms, 360.0);
        // A fusão faz a entrada: a abertura do nível novo já está feita.
        let now = Instant::now();
        let frame = menu_frame(&s, None, now);
        assert!(frame.since_open_ms > 30_000.0);
        let (look, from) = s.fusion_look(now).expect("no meio da fusão");
        assert!(look.mix < 0.5 && from.theme == "jellykit");
        assert!(s.fusion_look(now + Duration::from_millis(400)).is_none());
        // A subgaveta sem tema herda: sem fusão, com a abertura normal.
        assert_eq!(s.choose(1), Decision::Changed);
        assert_eq!(settle(&mut s), None);
        assert_eq!(s.level_theme, "cyberpunk");
        assert!(s.fusion.is_none());
        // Uma subgaveta com tema próprio vence a de cima.
        assert_eq!(s.choose(1), Decision::Changed);
        assert_eq!(settle(&mut s).as_deref(), Some("bauhaus"));
        // Volta: o inverso, de bauhaus para cyberpunk, e depois para a raiz.
        assert_eq!(s.back(), Decision::Changed);
        assert_eq!(settle(&mut s).as_deref(), Some("cyberpunk"));
        assert_eq!(
            s.fusion.as_ref().map(|f| f.from.path.clone()),
            Some(vec![0, 1, 1])
        );
        assert_eq!(s.back(), Decision::Changed);
        assert_eq!(settle(&mut s), None);
        assert_eq!(s.back(), Decision::Changed);
        assert_eq!(settle(&mut s).as_deref(), Some("jellykit"));
        assert_eq!(
            s.fusion.as_ref().map(|f| f.from.theme.as_str()),
            Some("cyberpunk")
        );
        // Gaveta sem tema na raiz: o da raiz.
        assert_eq!(s.choose(1), Decision::Changed);
        assert_eq!(settle(&mut s), None);
        assert_eq!(s.level_theme, "jellykit");
        // Escolher uma folha não muda de nível.
        assert!(matches!(s.choose(0), Decision::Selected(_)));
        assert_eq!(settle(&mut s), None);
    }
    #[test]
    fn buffers_da_fusao_somem_quando_ela_acaba_ou_e_interrompida() {
        let pixmap = || tiny_skia::Pixmap::new(8, 8);
        let fill = |b: &mut FusionBuffers| {
            b.old_body = pixmap();
            b.old_backdrop = pixmap();
            b.new_backdrop = pixmap();
            b.canvas = pixmap();
            if let Some(body) = b.old_body.as_ref() {
                let _ = b.old_blur.body(body.as_ref(), 1.0, 1.0);
            }
        };
        let mut buffers = FusionBuffers::default();
        let mut s = themed_session("jellykit");
        // Fusão em curso: os buffers ficam.
        assert_eq!(s.choose(0), Decision::Changed);
        let t0 = Instant::now();
        assert!(s.settle_level(t0, |_| 360.0));
        fill(&mut buffers);
        assert!(buffers.held());
        buffers.settle(Some(&mut s), t0 + Duration::from_millis(100));
        assert!(buffers.held() && s.fusion.is_some());
        // Acabou: a fusão sai da sessão e os buffers são soltos, com o menu ainda aberto.
        buffers.settle(Some(&mut s), t0 + Duration::from_millis(400));
        assert!(s.fusion.is_none());
        assert!(!buffers.held());
        // Interrompida pela troca seca (voltar com a intensidade "Sem").
        assert_eq!(s.back(), Decision::Changed);
        assert!(s.settle_level(t0, |_| 360.0));
        fill(&mut buffers);
        assert_eq!(s.choose(0), Decision::Changed);
        assert!(s.settle_level(t0, |_| 0.0));
        buffers.settle(Some(&mut s), t0 + Duration::from_millis(10));
        assert!(!buffers.held());
        // Interrompida pelo menu fechando (sem sessão aberta).
        assert_eq!(s.back(), Decision::Changed);
        assert!(s.settle_level(t0, |_| 360.0));
        fill(&mut buffers);
        buffers.settle(None, t0 + Duration::from_millis(10));
        assert!(!buffers.held());
        // Soltar de novo não faz nada.
        assert!(!buffers.release());
    }
    #[test]
    fn intensidade_sem_troca_o_tema_seco() {
        let mut s = themed_session("jellykit");
        let before = s.animation;
        assert_eq!(s.choose(0), Decision::Changed);
        assert!(s.settle_level(Instant::now(), |_| 0.0));
        assert_eq!(s.level_theme, "cyberpunk");
        assert!(s.fusion.is_none());
        // Sem fusão, o nível novo tem a abertura dele (que, nessa intensidade, é parada).
        assert!(s.animation >= before);
    }
    #[test]
    fn o_tema_do_botao_vale_fora_das_gavetas_com_tema() {
        // A raiz vem do botão (o App resolve: botão, senão o geral).
        let mut s = themed_session("memphis");
        assert_eq!(s.theme_at(&[]), "memphis");
        assert_eq!(s.theme_at(&[1]), "memphis");
        assert_eq!(s.theme_at(&[0]), "cyberpunk");
        assert_eq!(s.theme_at(&[0, 1]), "cyberpunk");
        assert_eq!(s.theme_at(&[0, 1, 1]), "bauhaus");
        assert_eq!(s.choose(1), Decision::Changed);
        assert_eq!(settle(&mut s), None);
        assert_eq!(s.level_theme, "memphis");
    }
    #[test]
    fn troca_de_temas_so_conta_para_a_pilula_se_o_tema_dela_mudou() {
        let catalog = toolbox_radial::builtin_catalog();
        let theme = |name: &str| {
            (
                catalog.resolve(name).expect("tema pronto"),
                MotionSettings::default(),
                BackdropMode::Disco,
            )
        };
        let with =
            |name: &str, motion: MotionSettings| (theme(name).0, motion, BackdropMode::Disco);
        let geral = Skins::new(vec![theme("jellykit"), theme("memphis")]);
        // O teste de tema troca o geral; a pílula do botão em memphis continua igual.
        let teste = Skins::new(vec![theme("bauhaus"), theme("memphis")]);
        assert!(geral.same_as(&teste, Some("memphis")));
        assert!(!geral.same_as(&teste, None));
        // Reenviar os mesmos temas não muda nada; mudar o tempo, a amplitude ou o loop, sim.
        let igual = Skins::new(vec![theme("jellykit"), theme("memphis")]);
        assert!(geral.same_as(&igual, None));
        for motion in [
            MotionSettings {
                time_scale: 0.0,
                ..MotionSettings::default()
            },
            MotionSettings {
                amplitude: 0.5,
                ..MotionSettings::default()
            },
            MotionSettings {
                loop_on: false,
                ..MotionSettings::default()
            },
        ] {
            let outro = Skins::new(vec![theme("jellykit"), with("memphis", motion)]);
            assert!(!geral.same_as(&outro, Some("memphis")), "{motion:?}");
            assert!(geral.same_as(&outro, None), "{motion:?}");
        }
        // Um nome que sumiu cai no geral: muda se o geral é outro tema.
        let sem_memphis = Skins::new(vec![theme("jellykit")]);
        assert!(!geral.same_as(&sem_memphis, Some("memphis")));
    }
    #[test]
    fn mudar_so_o_fundo_nao_refaz_a_pilula() {
        use toolbox_core::theme::VariantLetter;
        let catalog = toolbox_radial::builtin_catalog();
        let theme = |name: &str, mode: BackdropMode| {
            let theme = catalog.resolve(name).expect("tema pronto");
            (theme, MotionSettings::default(), mode)
        };
        // O `menu_backdrop` geral passou de disco para anel: muda o modo de todos os temas
        // que não têm o seu.
        let antes = Skins::new(vec![
            theme("jellykit", BackdropMode::Disco),
            theme("memphis", BackdropMode::Disco),
        ]);
        let mut depois = Skins::new(vec![
            theme("jellykit", BackdropMode::Anel),
            theme("memphis", BackdropMode::Anel),
        ]);
        // A pílula de um trabalho em andamento (tema do botão ou o geral) fica.
        assert!(antes.same_as(&depois, Some("memphis")));
        assert!(antes.same_as(&depois, None));
        // O menu, sim, abre no modo novo, com a versão do tema para esse modo.
        let memphis = catalog.resolve("memphis").expect("tema pronto");
        assert_eq!(
            depois.skin(Some("memphis")).backdrop(),
            (
                BackdropMode::Anel,
                memphis.backdrop.letter(BackdropMode::Anel)
            )
        );
        assert_eq!(
            depois.skin(None).backdrop(),
            (BackdropMode::Anel, VariantLetter::A)
        );
        // E o tema que chega ao `Skin` é o do catálogo, sem o modo gravado nele.
        assert_eq!(depois.skin(Some("memphis")).theme(), &memphis);
    }
    #[test]
    fn so_a_acao_solta_com_tema_conhecido_ganha_pilula_propria() {
        let catalog = toolbox_radial::builtin_catalog();
        let theme = |name: &str| {
            (
                catalog.resolve(name).expect("tema pronto"),
                MotionSettings::default(),
                BackdropMode::Disco,
            )
        };
        let mut skins = Skins::new(vec![theme("comando"), theme("pixel")]);
        let mut menu = test_menu();
        menu.items[0].theme = Some("pixel".into());
        menu.items[0].icon = Some("edit-copy".into());
        menu.items[1].icon = Some("edit-copy".into());
        menu.items[2].theme = Some("nao-existe".into());
        menu.items[3].action = Some(toolbox_core::Action::ClipboardHistory);
        menu.items[3].theme = Some("pixel".into());
        let mut drawer = menu.items[1].clone();
        drawer.action = None;
        drawer.theme = Some("pixel".into());
        drawer.items = vec![menu.items[1].clone()];
        menu.items.push(drawer);
        let looks = skins.item_looks(&menu.items);
        let pixel = looks[0].clone().expect("ação solta com tema");
        assert_eq!(pixel.theme().name, "pixel");
        assert!(looks[1..].iter().all(Option::is_none), "{looks:?}");
        // O visual de cada tema é montado uma vez só.
        let again = skins.item_looks(&menu.items);
        assert!(Arc::ptr_eq(&pixel, again[0].as_ref().expect("igual")));
        // O ícone do item com tema próprio vem dos ícones do tema dele.
        let comando = catalog.resolve("comando").expect("tema pronto");
        let mut session = Session::new(menu.clone(), OpenMode::Click);
        session.prepare_glyphs(&comando, &skins, 32);
        let own = &session.glyphs[&(vec![], 0, 32)];
        assert_eq!(
            own,
            &icons::action_glyph(&menu.items[0], pixel.theme(), 32, 0)
        );
        assert_ne!(own, &icons::action_glyph(&menu.items[0], &comando, 32, 0));
        assert_eq!(
            session.glyphs[&(vec![], 1, 32)],
            icons::action_glyph(&menu.items[1], &comando, 32, 1)
        );
    }
    #[test]
    fn pills_wear_the_theme_and_its_motion() {
        let theme = toolbox_radial::builtin_catalog()
            .resolve("bege")
            .expect("tema");
        let entry = |time_scale: f32| {
            let motion = MotionSettings {
                time_scale,
                ..MotionSettings::default()
            };
            let mut skins = Skins::new(vec![(theme.clone(), motion, BackdropMode::default())]);
            assert_eq!(skins.pill(None).theme().pill, theme.pill);
            skins.pill(None).pill_entry_ms()
        };
        assert!(entry(1.0) > 0.0);
        assert_eq!(entry(0.0), 0.0, "Reduzir movimento do KDE");
    }

    #[test]
    fn skins_resolvem_o_nome_e_ficam_num_cache_limitado() {
        let catalog = toolbox_radial::builtin_catalog();
        let theme = |name: &str| {
            (
                catalog.resolve(name).expect("tema pronto"),
                MotionSettings::default(),
                BackdropMode::Disco,
            )
        };
        let mut skins = Skins::new(vec![
            theme("jellykit"),
            (
                catalog.resolve("memphis").expect("tema pronto"),
                MotionSettings {
                    time_scale: 2.0,
                    amplitude: 0.5,
                    loop_on: false,
                },
                BackdropMode::Disco,
            ),
            (
                catalog.resolve("cyberpunk").expect("tema pronto"),
                MotionSettings {
                    time_scale: 0.0,
                    ..MotionSettings::default()
                },
                BackdropMode::Disco,
            ),
            theme("bauhaus"),
            theme("bege"),
            theme("noturno"),
        ]);
        // O botão vence o geral; sem nome ou com nome desconhecido, o geral.
        assert_eq!(skins.known(Some("memphis")), "memphis");
        assert_eq!(skins.known(None), "jellykit");
        assert_eq!(skins.known(Some("nao-existe")), "jellykit");
        assert_eq!(skins.skin(Some("nao-existe")).theme().name, "jellykit");
        // Cada tema com o movimento dele (cyberpunk em "Sem": troca seca), loop incluído.
        assert_eq!(skins.skin(Some("cyberpunk")).fusion_ms(), 0.0);
        assert!(skins.skin(Some("cyberpunk")).motion_loop());
        let memphis = skins.skin(Some("memphis"));
        assert_eq!(memphis.fusion_ms(), toolbox_radial::FUSION_MS * 2.0);
        assert_eq!(memphis.amplitude(), 0.5);
        assert!(!memphis.motion_loop());
        assert_eq!(
            skins.skin(Some("jellykit")).fusion_ms(),
            toolbox_radial::FUSION_MS
        );
        // Montar mais que o limite troca o menos usado, sem mexer no índice dos outros.
        let a = skins.index(Some("jellykit"));
        for name in ["bauhaus", "bege", "noturno", "memphis"] {
            skins.index(Some(name));
            skins.index(Some("jellykit"));
        }
        assert!(skins.built.len() <= SKIN_CACHE);
        assert_eq!(skins.index(Some("jellykit")), a);
        assert_eq!(skins.get(a).theme().name, "jellykit");
        let b = skins.index(Some("bege"));
        assert_eq!(skins.index(Some("jellykit")), a);
        assert_eq!(skins.get(b).theme().name, "bege");
    }
    #[test]
    fn destaque_de_cada_item_vai_para_o_skin() {
        let mut menu = test_menu();
        menu.items[1].highlight = Some(Highlight {
            color: Some(toolbox_core::Rgba::new(229, 72, 77, 255)),
            shape: Some(toolbox_core::theme::ItemShape::Circle),
        });
        let h = highlights(&menu.items);
        assert_eq!(h.len(), 4);
        assert_eq!(h[0], Highlight::default());
        assert_eq!(h[1], menu.items[1].highlight.expect("destaque"));
    }
    fn session(mode: OpenMode) -> Session {
        let mut s = Session::new(test_menu(), mode);
        s.enter((200.0, 200.0));
        s
    }
    #[test]
    fn session_reuses_resolved_glyphs_for_each_size() {
        let mut menu = test_menu();
        menu.items[0].icon = Some("edit-copy".into());
        let mut child = menu.items[1].clone();
        child.icon = Some("edit-paste".into());
        menu.items[0].items.push(child);
        let mut session = Session::new(menu, OpenMode::Click);
        let theme = Theme::toolbox();
        let skins = Skins::new(Vec::new());
        session.prepare_glyphs(&theme, &skins, 32);
        let key = (vec![], 0, 32);
        let first = session.glyphs[&key].clone().expect("glyph");
        session.prepare_glyphs(&theme, &skins, 32);
        assert!(Arc::ptr_eq(&first, session.glyphs[&key].as_ref().unwrap()));
        assert_eq!(session.glyph_sizes.len(), 1);
        session.prepare_glyphs(&theme, &skins, 48);
        assert_eq!(session.glyph_sizes.len(), 2);
        assert_eq!(session.glyphs.len(), session.menu.items.len() * 2);
        session.path = vec![0];
        session.prepare_glyphs(&theme, &skins, 32);
        assert_eq!(session.glyphs.len(), session.menu.items.len() * 2 + 1);
        assert!(session.glyphs[&(vec![0], 0, 32)].is_some());
        session.path.clear();
        session.prepare_glyphs(&theme, &skins, 32);
        assert!(Arc::ptr_eq(&first, session.glyphs[&key].as_ref().unwrap()));
    }

    #[test]
    fn escolha_sai_na_hora_e_o_fechamento_anima_depois() {
        let (tx, rx) = mpsc::channel();
        let mut s = session(OpenMode::HeldButton);
        s.cursor = Some((200.0, -2000.0));
        let Decision::Selected(path) = s.release() else {
            panic!("esperava uma escolha");
        };
        let now = Instant::now();
        let closing = begin_close(
            Some(s),
            Some(MenuOutcome::Selected(path.clone())),
            |_| 240.0,
            now,
            &tx,
        )
        .expect("fechamento animado");
        // O daemon já recebeu a escolha (e solta a entrada) antes de qualquer quadro do
        // fechamento, que ainda vai durar 240 ms.
        match rx.try_recv() {
            Ok(DaemonEvent::Menu {
                outcome: MenuOutcome::Selected(p),
                ..
            }) => assert_eq!(p, path),
            other => panic!("desfecho não entregue na hora: {other:?}"),
        }
        assert!(!closing.done(now));
        assert!(!closing.done(now + Duration::from_millis(239)));
        assert!(closing.done(now + Duration::from_millis(240)));
        assert_eq!(closing.elapsed_ms(now + Duration::from_millis(100)), 100.0);
    }
    #[test]
    fn desfecho_leva_a_geracao_da_sessao() {
        let (tx, rx) = mpsc::channel();
        // Fechamento animado: o desfecho sai na hora, com a geração da sessão.
        let mut s = session(OpenMode::Click);
        s.generation = 7;
        assert!(
            begin_close(
                Some(s),
                Some(MenuOutcome::Cancelled),
                |_| 240.0,
                Instant::now(),
                &tx
            )
            .is_some()
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(DaemonEvent::Menu {
                generation: 7,
                outcome: MenuOutcome::Cancelled,
            })
        ));
        // Fechamento na hora (o caminho do `finish_now`, sem animação nem menu na tela): idem.
        let mut s = Session::new(test_menu(), OpenMode::Click);
        s.generation = 7;
        assert!(
            begin_close(
                Some(s),
                Some(MenuOutcome::Selected(vec![1])),
                |_| 0.0,
                Instant::now(),
                &tx
            )
            .is_none()
        );
        match rx.try_recv() {
            Ok(DaemonEvent::Menu {
                generation: 7,
                outcome: MenuOutcome::Selected(p),
            }) => assert_eq!(p, vec![1]),
            other => panic!("esperava o desfecho da geração 7: {other:?}"),
        }
    }
    #[test]
    fn temas_durante_o_fechamento_esperam_o_fim_dele() {
        let mut pending = PendingThemes::default();
        let named = |name: &str| {
            let mut theme = Theme::toolbox();
            theme.name = name.into();
            vec![(theme, MotionSettings::default(), BackdropMode::Disco)]
        };
        // Sem fechamento em curso: entram já, nada fica guardado.
        let now = pending.offer(false, named("a"));
        assert_eq!(now.map(|t| t[0].0.name.clone()), Some("a".into()));
        assert!(pending.take().is_none());
        // Durante o fechamento: ficam para o fim dele; só o último envio vale.
        assert!(pending.offer(true, named("b")).is_none());
        assert!(pending.offer(true, named("c")).is_none());
        let later = pending.take();
        assert_eq!(later.map(|t| t[0].0.name.clone()), Some("c".into()));
        // Aplicados uma vez só.
        assert!(pending.take().is_none());
    }
    #[test]
    fn foco_recomeca_ao_entrar_na_gaveta_com_o_mesmo_indice() {
        let mut menu = test_menu();
        let child = menu.items[1].clone();
        // Todo item é gaveta, para valer qualquer índice que esteja no alto.
        for item in &mut menu.items {
            item.action = None;
            item.items = vec![child.clone(); 4];
        }
        let mut s = Session::new(menu, OpenMode::Click);
        s.enter((200.0, 200.0));
        let t0 = Instant::now();
        s.cursor = Some((200.0, 100.0));
        s.track_focus(t0);
        let Some((path, index)) = s.focused.clone() else {
            panic!("esperava um item em foco");
        };
        assert!(path.is_empty());
        assert_eq!(s.choose(index), Decision::Changed);
        // Na gaveta, o ponteiro volta ao mesmo índice: é outro item, o ciclo recomeça.
        let c = s.center.expect("centro da gaveta");
        s.cursor = Some((c.0, c.1 - 100.0));
        let t1 = t0 + Duration::from_millis(500);
        s.track_focus(t1);
        assert_eq!(s.focused, Some((vec![index], index)));
        assert_eq!(s.focus_since, t1);
    }
    #[test]
    fn fechamento_guarda_a_escolha_e_congela_o_foco() {
        let (tx, _rx) = mpsc::channel();
        let mut s = session(OpenMode::Click);
        let t0 = Instant::now();
        s.cursor = Some((200.0, 100.0));
        s.track_focus(t0);
        assert!(s.focused.is_some());
        // O mesmo item continua em foco: o ciclo não recomeça.
        s.track_focus(t0 + Duration::from_millis(50));
        assert_eq!(s.focus_since, t0);
        let open = menu_frame(&s, None, t0 + Duration::from_millis(300));
        assert_eq!(open.closing_ms, None);
        assert_eq!(open.since_focus_ms, 300.0);
        let closed_at = t0 + Duration::from_millis(400);
        let c = begin_close(
            Some(s),
            Some(MenuOutcome::Selected(vec![0])),
            |_| 384.0,
            closed_at,
            &tx,
        )
        .expect("fechamento animado");
        assert!(c.chosen);
        let f = menu_frame(&c.session, Some(&c), closed_at + Duration::from_millis(100));
        assert_eq!(f.closing_ms, Some(100.0));
        assert!(f.chosen);
        // O foco ficou no instante em que o menu fechou.
        assert_eq!(f.since_focus_ms, 400.0);
        // Cancelar não anima seleção.
        let s = session(OpenMode::Click);
        let c = begin_close(
            Some(s),
            Some(MenuOutcome::Cancelled),
            |_| 240.0,
            closed_at,
            &tx,
        )
        .expect("fechamento animado");
        assert!(!menu_frame(&c.session, Some(&c), closed_at).chosen);
    }
    #[test]
    fn sem_animacao_ou_sem_menu_na_tela_fecha_na_hora() {
        let (tx, rx) = mpsc::channel();
        // Intensidade 0 (fechamento de 0 ms): desfecho entregue, nada a animar.
        let s = session(OpenMode::Click);
        assert!(
            begin_close(
                Some(s),
                Some(MenuOutcome::Cancelled),
                |_| 0.0,
                Instant::now(),
                &tx
            )
            .is_none()
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(DaemonEvent::Menu {
                outcome: MenuOutcome::Cancelled,
                ..
            })
        ));
        // Menu que nunca apareceu (sem `enter`): idem.
        let s = Session::new(test_menu(), OpenMode::Click);
        assert!(
            begin_close(
                Some(s),
                Some(MenuOutcome::Cancelled),
                |_| 240.0,
                Instant::now(),
                &tx
            )
            .is_none()
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(DaemonEvent::Menu {
                outcome: MenuOutcome::Cancelled,
                ..
            })
        ));
        // Sem sessão: nada sai.
        assert!(
            begin_close(
                None,
                Some(MenuOutcome::Cancelled),
                |_| 240.0,
                Instant::now(),
                &tx
            )
            .is_none()
        );
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn held_far_selects_by_direction() {
        let mut s = session(OpenMode::HeldButton);
        s.cursor = Some((200.0, -2000.0));
        assert_eq!(s.release(), Decision::Selected(vec![0]));
    }
    #[test]
    fn center_release_switches_to_click() {
        let mut s = session(OpenMode::HeldButton);
        assert_eq!(s.release(), Decision::Changed);
        assert_eq!(s.mode, OpenMode::Click);
        s.cursor = Some((200.0, 100.0));
        assert_eq!(s.click(0x110), Decision::Selected(vec![0]));
    }
    #[test]
    fn first_ring_frame_is_already_visible() {
        let s = session(OpenMode::Click);
        let t = s.animation.elapsed().as_secs_f32() * 1000.0 / OPEN_ANIMATION_MS as f32;
        // O 1º quadro precisa passar do limiar do `wp_presentation` (0,02) e ter opacidade.
        assert!(t >= 0.05, "animação começou em {t}");
        assert!(t < 0.5, "adiantamento grande demais: {t}");
    }
    #[test]
    fn early_release_waits_for_enter() {
        let mut s = Session::new(test_menu(), OpenMode::HeldButton);
        assert_eq!(s.release(), Decision::None);
        assert!(s.pending_release);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Changed);
        assert_eq!(s.mode, OpenMode::Click);
    }
    #[test]
    fn click_outside_and_right_cancel() {
        let mut s = session(OpenMode::Click);
        s.cursor = Some((200.0, -2000.0));
        assert_eq!(s.click(0x110), Decision::Cancelled);
        assert_eq!(s.click(0x111), Decision::Cancelled);
        assert_eq!(s.click(0x112), Decision::None);
    }
    #[test]
    fn submenu_preserves_full_path_and_recenters() {
        let child = test_menu().items.remove(0);
        let menu = Menu {
            items: vec![MenuItem {
                label: "Sub".into(),
                icon: None,
                action: None,
                items: vec![child],
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            }],
        };
        let mut s = Session::new(menu, OpenMode::HeldButton);
        s.enter((200.0, 200.0));
        s.cursor = Some((200.0, 100.0));
        assert_eq!(s.release(), Decision::Changed);
        assert_eq!(s.center, Some((200.0, 100.0)));
        assert_eq!(s.path, vec![0]);
        assert_eq!(s.mode, OpenMode::Click);
        s.cursor = Some((200.0, 0.0));
        assert_eq!(s.click(0x110), Decision::Selected(vec![0, 0]));
    }
    /// Raiz com "Sub" (0) e "Folha" (1); "Sub" tem "Neto" (0) e "Folha" (1); "Neto" tem folhas.
    fn nested_menu() -> Menu {
        let sub = |label: &str, items: Vec<MenuItem>| MenuItem {
            label: label.into(),
            icon: None,
            action: None,
            items,
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        };
        let leaf = |label: &str| MenuItem {
            label: label.into(),
            ..test_menu().items.remove(0)
        };
        let neto = sub("Neto", test_menu().items);
        Menu {
            items: vec![sub("Sub", vec![neto, leaf("Folha")]), leaf("Folha")],
        }
    }
    /// Abre `nested_menu` em (500, 500), no modo clique.
    fn nested_session() -> Session {
        let mut s = Session::new(nested_menu(), OpenMode::Click);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((500.0, 500.0));
        s
    }
    /// Clica no item que fica na direção (dx, dy) a partir do centro atual.
    fn click_dir(s: &mut Session, dx: f64, dy: f64) -> Decision {
        let c = s.center.unwrap_or_default();
        s.cursor = Some((c.0 + dx, c.1 + dy));
        s.click(0x110)
    }
    fn click_center(s: &mut Session) -> Decision {
        click_dir(s, 0.0, 0.0)
    }
    #[test]
    fn center_click_goes_back_one_level_at_the_same_center() {
        let mut s = nested_session();
        assert!(!s.back_hovered(), "raiz não tem voltar");
        assert_eq!(click_dir(&mut s, 0.0, -100.0), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        let sub_center = s.center;
        s.cursor = sub_center;
        assert!(s.back_hovered());
        assert_eq!(s.hover(), (Hit::Center, true));
        let before = s.animation;
        assert_eq!(click_center(&mut s), Decision::Changed);
        assert!(s.path.is_empty());
        assert_eq!(s.center, sub_center, "o menu pai não pula");
        assert!(s.animation > before, "reabre com a animação");
        assert_eq!(s.mode, OpenMode::Click);
        assert!(!s.back_hovered());
    }
    #[test]
    fn going_back_two_levels_then_choosing_keeps_the_full_path() {
        let mut s = nested_session();
        assert_eq!(click_dir(&mut s, 0.0, -100.0), Decision::Changed);
        assert_eq!(click_dir(&mut s, 0.0, -100.0), Decision::Changed);
        assert_eq!(s.path, vec![0, 0]);
        assert_eq!(click_center(&mut s), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        assert_eq!(click_center(&mut s), Decision::Changed);
        assert!(s.path.is_empty());
        // Na raiz, o centro volta a cancelar.
        let mut root = nested_session();
        assert_eq!(click_center(&mut root), Decision::Cancelled);
        assert_eq!(root.back(), Decision::None);
        // Depois de voltar, entrar de novo e escolher dá o caminho completo.
        assert_eq!(click_dir(&mut s, 0.0, -100.0), Decision::Changed);
        assert_eq!(
            click_dir(&mut s, 0.0, 100.0),
            Decision::Selected(vec![0, 1])
        );
        let mut s = nested_session();
        click_dir(&mut s, 0.0, -100.0);
        click_dir(&mut s, 0.0, -100.0);
        click_center(&mut s);
        assert_eq!(click_dir(&mut s, 0.0, -100.0), Decision::Changed);
        assert_eq!(
            click_dir(&mut s, 100.0, 0.0),
            Decision::Selected(vec![0, 0, 1])
        );
    }
    #[test]
    fn held_release_on_submenu_center_switches_to_click_not_back() {
        let mut s = Session::new(nested_menu(), OpenMode::HeldButton);
        s.enter((500.0, 500.0));
        s.cursor = Some((500.0, 400.0));
        assert_eq!(s.release(), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        // `choose` já passa o submenu para o modo clique; força o arrastar para conferir.
        s.mode = OpenMode::HeldButton;
        s.cursor = s.center;
        assert_eq!(s.release(), Decision::Changed);
        assert_eq!(s.path, vec![0], "soltar no centro não volta");
        assert_eq!(s.mode, OpenMode::Click);
        // Clique direito continua cancelando tudo.
        assert_eq!(s.click(0x111), Decision::Cancelled);
    }
    #[test]
    fn parent_menu_fits_on_screen_after_going_back() {
        let mut s = nested_session();
        click_dir(&mut s, 0.0, -100.0);
        // Simula um submenu com centro fora da área em que o menu cabe (tela mudou).
        s.center = Some((3.0, 3.0));
        s.cursor = s.center;
        assert_eq!(click_center(&mut s), Decision::Changed);
        assert!(s.path.is_empty());
        assert!(fits(&s), "{:?}", s.center);
        // Ajustado à tela, o ponteiro parado não escolhe nada até mexer.
        assert_eq!(s.selection(), Hit::Center);
    }
    /// Tela de 1920×1080 com o menu aberto em `p`.
    fn session_at(p: (f64, f64), mode: OpenMode) -> Session {
        let mut s = Session::new(test_menu(), mode);
        s.bounds = Some((1920.0, 1080.0));
        s.enter(p);
        s
    }
    fn fits(s: &Session) -> bool {
        let e = menu_extent(s.items().len());
        let (cx, cy) = s.center.unwrap_or((-1.0, -1.0));
        cx - e >= 0.0 && cy - e >= 0.0 && cx + e <= 1920.0 && cy + e <= 1080.0
    }
    #[test]
    fn menu_fits_on_screen_at_edges_and_corners() {
        for p in [
            (0.0, 0.0),
            (1919.0, 0.0),
            (0.0, 1079.0),
            (1919.0, 1079.0),
            (960.0, 0.0),
            (960.0, 1079.0),
            (0.0, 540.0),
            (1919.0, 540.0),
            (30.0, 700.0),
        ] {
            let s = session_at(p, OpenMode::HeldButton);
            assert!(fits(&s), "{p:?} -> {:?}", s.center);
        }
        // Longe das bordas, o centro continua sob o cursor.
        let s = session_at((960.0, 540.0), OpenMode::HeldButton);
        assert_eq!(s.center, Some((960.0, 540.0)));
    }
    #[test]
    fn shifted_menu_does_not_select_before_the_pointer_moves() {
        let mut s = session_at((0.0, 540.0), OpenMode::HeldButton);
        assert_ne!(s.center, Some((0.0, 540.0)));
        assert_eq!(s.selection(), Hit::Center);
        // Soltar sem mexer deixa o menu aberto no modo clique, como no meio da tela.
        assert_eq!(s.release(), Decision::Changed);
        assert_eq!(s.mode, OpenMode::Click);
    }
    #[test]
    fn item_on_the_edge_side_is_reachable() {
        // Itens: 0 em cima, 1 à direita, 2 embaixo, 3 à esquerda.
        let mut s = session_at((0.0, 540.0), OpenMode::HeldButton);
        // Colado na borda esquerda, o cursor não vai mais para a esquerda: basta mexer um
        // pouco (para cima ou para baixo) e o item da esquerda fica escolhido.
        s.cursor = Some((0.0, 560.0));
        assert_eq!(s.release(), Decision::Selected(vec![3]));
        let mut s = session_at((960.0, 1079.0), OpenMode::HeldButton);
        s.cursor = Some((940.0, 1079.0));
        assert_eq!(s.release(), Decision::Selected(vec![2]));
        let mut s = session_at((1919.0, 0.0), OpenMode::HeldButton);
        let c = s.center.unwrap_or_default();
        s.cursor = Some((c.0 + 120.0, c.1));
        assert_eq!(s.release(), Decision::Selected(vec![1]));
    }
    #[test]
    fn submenu_opened_at_the_edge_also_fits() {
        let child = test_menu().items.remove(0);
        let menu = Menu {
            items: vec![MenuItem {
                label: "Sub".into(),
                icon: None,
                action: None,
                items: vec![child],
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            }],
        };
        let mut s = Session::new(menu, OpenMode::HeldButton);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((960.0, 300.0));
        s.cursor = Some((960.0, 2.0));
        assert_eq!(s.release(), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        assert!(fits(&s), "{:?}", s.center);
    }
    #[test]
    fn screen_smaller_than_the_menu_centers_it() {
        let mut s = Session::new(test_menu(), OpenMode::Click);
        s.bounds = Some((300.0, 300.0));
        s.enter((10.0, 10.0));
        assert_eq!(s.center, Some((150.0, 150.0)));
    }
    #[test]
    fn release_in_click_does_not_select() {
        assert_eq!(session(OpenMode::Click).release(), Decision::None);
    }
    #[test]
    fn held_left_click_acts_as_release() {
        let mut s = session(OpenMode::HeldButton);
        s.cursor = Some((200.0, -2000.0));
        assert_eq!(s.click(0x110), Decision::Selected(vec![0]));
        let mut s = session(OpenMode::HeldButton);
        assert_eq!(s.click(0x110), Decision::Changed);
        assert_eq!(s.mode, OpenMode::Click);
        assert_eq!(
            session(OpenMode::HeldButton).click(0x111),
            Decision::Cancelled
        );
    }
    fn pad_session(menu: Menu) -> Session {
        let mut s = Session::new(menu, OpenMode::HeldButton);
        s.pad = true;
        s.enter((300.0, 300.0));
        s
    }
    #[test]
    fn pad_aim_picks_the_item_in_that_direction_and_a_activates() {
        let mut s = pad_session(test_menu());
        assert_eq!(s.selection(), Hit::Center);
        // Para cima = item 0; para a direita = item 1 (sentido horário a partir do topo).
        s.pad_aim(0.0, -0.8, AimSource::Left);
        assert_eq!(s.selection(), Hit::Item(0));
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.selection(), Hit::Item(1));
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![1]));
    }
    #[test]
    fn pad_release_at_the_center_cancels() {
        let mut s = pad_session(test_menu());
        s.pad_aim(0.0, -0.8, AimSource::Left);
        s.pad_aim(0.0, 0.0, AimSource::Left);
        assert_eq!(s.selection(), Hit::Center);
        assert_eq!(s.pad_release(false), Decision::Cancelled);
        // Sem nunca apontar também cancela.
        assert_eq!(
            pad_session(test_menu()).pad_release(false),
            Decision::Cancelled
        );
    }
    #[test]
    fn pad_a_confirms_and_b_cancels() {
        let mut s = pad_session(test_menu());
        assert_eq!(
            s.pad_confirm(),
            Decision::None,
            "sem item apontado, A não faz nada"
        );
        s.pad_aim(-0.8, 0.0, AimSource::Left);
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![3]));
        assert_eq!(pad_session(test_menu()).pad_cancel(), Decision::Cancelled);
    }
    #[test]
    fn pad_aim_never_opens_a_drawer_by_itself_and_a_then_b_go_in_and_back() {
        let mut s = pad_session(themed_menu());
        // Apontar (mesmo com o analógico todo empurrado) só destaca a gaveta 0 ("Neon").
        s.pad_aim(0.0, -0.8, AimSource::Left);
        s.pad_aim(0.0, -1.0, AimSource::Left);
        assert!(s.path.is_empty());
        assert_eq!(s.selection(), Hit::Item(0));
        // `A` (ou o direito, que vira um `A`) abre a gaveta.
        assert_eq!(s.pad_confirm(), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        assert_eq!(
            s.selection(),
            Hit::Center,
            "dentro da gaveta, o cursor volta ao centro"
        );
        // Soltar o gatilho no centro da gaveta cancela; B volta um nível.
        assert_eq!(s.pad_cancel(), Decision::Changed);
        assert!(s.path.is_empty());
        assert_eq!(s.pad_cancel(), Decision::Cancelled);
    }
    #[test]
    fn pad_shortcut_picks_the_item_of_the_current_drawer_with_that_button() {
        let mut menu = test_menu();
        menu.items[2].pad_button = Some(0x133);
        menu.items[0].pad_button = Some(0x134);
        assert_eq!(
            pad_session(menu.clone()).pad_shortcut(0x133),
            Decision::Selected(vec![2])
        );
        assert_eq!(
            pad_session(menu.clone()).pad_shortcut(0x134),
            Decision::Selected(vec![0])
        );
        let mut s = pad_session(menu);
        assert_eq!(s.pad_shortcut(0x136), Decision::None, "ninguém usa o LB");
        // Sem o menu posicionado, o botão não faz nada (não há o que escolher ainda).
        let mut early = Session::new(test_menu(), OpenMode::HeldButton);
        early.pad = true;
        assert_eq!(early.pad_shortcut(0x133), Decision::None);
    }
    #[test]
    fn pad_shortcut_opens_a_drawer_and_sees_the_whole_menu_from_any_level() {
        let mut menu = themed_menu();
        menu.items[0].pad_button = Some(0x133);
        menu.items[0].items[0].pad_button = Some(0x134);
        // Da raiz, o botão do item de dentro abre a gaveta e roda o item de uma vez.
        assert_eq!(
            pad_session(menu.clone()).pad_shortcut(0x134),
            Decision::Selected(vec![0, 0])
        );
        let mut s = pad_session(menu);
        assert_eq!(s.pad_shortcut(0x133), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        assert_eq!(s.pad_shortcut(0x134), Decision::Selected(vec![0, 0]));
    }
    #[test]
    fn pad_shortcut_of_a_drawer_navigates_to_it_from_another_drawer() {
        let mut menu = themed_menu();
        menu.items[0].pad_button = Some(0x133);
        menu.items[1].pad_button = Some(0x134);
        let mut s = pad_session(menu);
        assert_eq!(s.pad_shortcut(0x133), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        // Dentro da gaveta 0, o botão da gaveta 2 leva até ela, com animação e centro.
        s.level_change = None;
        assert_eq!(s.pad_shortcut(0x134), Decision::Changed);
        assert_eq!(s.path, vec![1]);
        assert!(s.level_change.is_some(), "a troca de nível anima");
        assert_eq!(s.selection(), Hit::Center);
        assert_eq!(s.cursor, s.center);
    }
    #[test]
    fn pad_shortcut_runs_an_action_that_lives_in_another_drawer() {
        let mut menu = themed_menu();
        menu.items[0].items[0].pad_button = Some(0x134);
        menu.items[2].pad_button = Some(0x133);
        let mut s = pad_session(menu);
        // Com a gaveta "Simples" aberta, o botão do item de "Neon" roda esse item.
        s.pad_enter_drawer(1, (300.0, 300.0));
        assert_eq!(s.pad_shortcut(0x134), Decision::Selected(vec![0, 0]));
        // E o item da raiz também roda, de dentro da gaveta.
        let mut menu = themed_menu();
        menu.items[2].pad_button = Some(0x133);
        let mut s = pad_session(menu);
        s.pad_enter_drawer(1, (300.0, 300.0));
        assert_eq!(s.pad_shortcut(0x133), Decision::Selected(vec![2]));
    }
    #[test]
    fn pad_menu_labels_show_the_button_name_and_leave_unbound_items_alone() {
        let mut menu = themed_menu();
        let original = menu.items[1].label.clone();
        menu.items[0].pad_button = Some(0x133);
        menu.items[0].items[0].pad_button = Some(0x136);
        let inner = menu.items[0].items[0].label.clone();
        label_pad_buttons(&mut menu.items);
        assert!(
            menu.items[0].label.ends_with(" · X"),
            "{}",
            menu.items[0].label
        );
        assert_eq!(menu.items[0].items[0].label, format!("{inner} · LB"));
        assert_eq!(menu.items[1].label, original);
    }
    #[test]
    fn pad_release_over_a_highlight_keeps_the_menu_open_and_over_nothing_cancels() {
        for source in [AimSource::Left, AimSource::Dpad, AimSource::Right] {
            let mut s = pad_session(themed_menu());
            s.pad_aim(0.0, -0.8, source);
            assert_eq!(s.pad_release(false), Decision::None, "{source:?}");
            assert_eq!(s.pad_release(true), Decision::None, "{source:?} stay_open");
            // Na gaveta, `A` escolhe a folha apontada.
            assert_eq!(s.pad_confirm(), Decision::Changed);
            s.pad_aim(0.0, -0.8, source);
            assert_eq!(s.pad_confirm(), Decision::Selected(vec![0, 0]));
        }
        // Nada destacado: cancela, a menos que `stay_open` mantenha o menu aberto.
        let mut s = pad_session(test_menu());
        assert_eq!(s.pad_release(true), Decision::None);
        assert_eq!(s.pad_release(false), Decision::Cancelled);
    }
    #[test]
    fn pad_release_judges_the_real_selection_not_the_last_aim() {
        // Esquerdo → `A` numa gaveta → soltar: dentro da gaveta nada está destacado (o cursor
        // voltou ao centro), então o menu cancela mesmo que o último `Aim` fosse um destaque.
        let mut s = pad_session(themed_menu());
        s.pad_aim(0.0, -0.8, AimSource::Left);
        assert_eq!(s.pad_confirm(), Decision::Changed);
        assert_eq!(s.selection(), Hit::Center);
        assert_eq!(s.pad_release(false), Decision::Cancelled);
        assert_eq!(s.pad_release(true), Decision::None);
    }
    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }
    #[test]
    fn pad_right_stick_activates_only_after_the_same_slice_holds_for_the_stable_time() {
        let t0 = Instant::now();
        let mut s = pad_session(test_menu());
        s.pad_right(0.0, 0.0, t0); // armado
        s.pad_aim(0.0, -0.9, AimSource::Right);
        s.pad_right(0.0, -0.9, t0);
        assert_eq!(s.pad_deadline(), Some(at(t0, 30)));
        assert_eq!(s.pad_tick(at(t0, 29)), Decision::None);
        assert_eq!(s.pad_tick(at(t0, 30)), Decision::Selected(vec![0]));
        // Só uma ativação por inclinação: sem rearme, nada mais agenda prazo.
        s.pad_right(0.0, -0.95, at(t0, 40));
        assert_eq!(s.pad_deadline(), None);
    }
    #[test]
    fn pad_right_stick_crossing_into_another_slice_restarts_the_count() {
        let t0 = Instant::now();
        let mut s = pad_session(test_menu());
        s.pad_right(0.0, 0.0, t0);
        // Quatro itens: a fronteira entre o 0 (cima) e o 1 (direita) fica a 45° do topo.
        let dir = |deg: f32| {
            let r = deg.to_radians();
            (r.sin(), -r.cos())
        };
        let (ax, ay) = dir(44.0);
        let (bx, by) = dir(48.0);
        s.pad_aim(ax, ay, AimSource::Right);
        s.pad_right(ax, ay, t0);
        s.pad_aim(bx, by, AimSource::Right);
        s.pad_right(bx, by, at(t0, 29));
        assert_eq!(
            s.pad_tick(at(t0, 30)),
            Decision::None,
            "a fatia mudou no ms 29"
        );
        assert_eq!(s.pad_tick(at(t0, 59)), Decision::Selected(vec![1]));
    }
    #[test]
    fn pad_right_stick_rearms_on_its_own_zero_even_when_the_left_stick_aims() {
        let t0 = Instant::now();
        let mut s = pad_session(themed_menu());
        s.pad_right(0.0, 0.0, t0);
        s.pad_aim(0.0, -0.9, AimSource::Right);
        s.pad_right(0.0, -0.9, t0);
        // A gaveta abre; o direito ainda está empurrado, então não ativa de novo.
        assert_eq!(s.pad_tick(at(t0, 30)), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        s.pad_right(0.0, -0.9, at(t0, 40));
        assert_eq!(s.pad_deadline(), None);
        // O esquerdo assume a mira; o direito volta ao centro: isso rearma.
        s.pad_aim(0.8, 0.0, AimSource::Left);
        s.pad_right(0.0, 0.0, at(t0, 100));
        s.pad_aim(0.0, -0.9, AimSource::Right);
        s.pad_right(0.0, -0.9, at(t0, 110));
        assert_eq!(s.pad_tick(at(t0, 140)), Decision::Selected(vec![0, 0]));
    }
    #[test]
    fn pad_right_stick_pushed_at_open_needs_to_recenter_first() {
        let t0 = Instant::now();
        let mut s = pad_session(test_menu());
        s.pad_aim(0.0, -0.9, AimSource::Right);
        s.pad_right(0.0, -0.9, t0);
        assert_eq!(s.pad_deadline(), None, "desarmado desde a abertura");
        s.pad_right(0.0, 0.0, at(t0, 10));
        s.pad_right(0.0, -0.9, at(t0, 20));
        assert_eq!(s.pad_tick(at(t0, 50)), Decision::Selected(vec![0]));
    }
    #[test]
    fn pad_right_stick_does_not_activate_when_the_left_stick_took_the_aim() {
        let t0 = Instant::now();
        let mut s = pad_session(test_menu());
        s.pad_right(0.0, 0.0, t0);
        s.pad_aim(0.0, -0.9, AimSource::Right);
        s.pad_right(0.0, -0.9, t0);
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.pad_tick(at(t0, 40)), Decision::None);
        assert_eq!(s.pad_deadline(), None);
    }
    #[test]
    fn releasing_the_trigger_neither_activates_nor_clears_the_right_stick_count() {
        let t0 = Instant::now();
        let mut s = pad_session(test_menu());
        s.pad_right(0.0, 0.0, t0);
        s.pad_aim(0.0, -0.9, AimSource::Right);
        s.pad_right(0.0, -0.9, t0);
        // Soltar antes dos 30 ms não escolhe a fatia ainda instável (nem com stay_open).
        assert_eq!(s.pad_release(false), Decision::None);
        assert_eq!(s.pad_release(true), Decision::None);
        assert_eq!(s.pad_deadline(), Some(at(t0, 30)));
        assert_eq!(s.pad_tick(at(t0, 30)), Decision::Selected(vec![0]));
    }
    #[test]
    fn pad_commands_before_the_menu_has_a_center_replay_in_order() {
        let early = |menu: Menu| {
            let mut s = Session::new(menu, OpenMode::HeldButton);
            s.pad = true;
            s
        };
        // Mira para cima → confirmar → mira para a direita: executa o de cima, não o último.
        let mut s = early(test_menu());
        s.pad_aim(0.0, -0.8, AimSource::Right);
        assert_eq!(s.pad_confirm(), Decision::None);
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Selected(vec![0]));
        // Mira para cima → confirmar → recentrar: a ação de cima não se perde.
        let mut s = early(test_menu());
        s.pad_aim(0.0, -0.8, AimSource::Right);
        s.pad_confirm();
        s.pad_aim(0.0, 0.0, AimSource::Right);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Selected(vec![0]));
        // Atalho de gaveta → atalho interno: os dois valem, em sequência.
        let mut menu = themed_menu();
        menu.items[0].pad_button = Some(0x133);
        menu.items[0].items[0].pad_button = Some(0x134);
        let mut s = early(menu);
        s.pad_shortcut(0x133);
        s.pad_shortcut(0x134);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Selected(vec![0, 0]));
        // Soltura sem mira → mira: a soltura cancela antes da mira existir.
        let mut s = early(test_menu());
        s.pad_release(false);
        s.pad_aim(0.0, -0.8, AimSource::Left);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Cancelled);
        // Mira → soltura: com destaque o menu fica aberto.
        let mut s = early(test_menu());
        s.pad_aim(0.0, -0.8, AimSource::Left);
        s.pad_release(false);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Changed);
        assert_eq!(s.selection(), Hit::Item(0));
    }
    #[test]
    fn pad_aim_works_when_the_menu_was_shifted_away_from_the_edge() {
        let mut s = Session::new(test_menu(), OpenMode::HeldButton);
        s.pad = true;
        s.bounds = Some((400.0, 400.0));
        s.enter((4.0, 4.0)); // colado no canto: o centro é deslocado para caber
        assert_ne!(s.center, Some((4.0, 4.0)));
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.selection(), Hit::Item(1));
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![1]));
    }
    #[test]
    fn pad_aim_and_release_before_the_menu_is_placed_apply_when_it_appears() {
        let mut s = Session::new(test_menu(), OpenMode::HeldButton);
        s.pad = true;
        assert_eq!(s.pad_aim(0.0, -0.8, AimSource::Left), Decision::None);
        assert_eq!(s.pad_confirm(), Decision::None, "A sem menu não faz nada");
        assert_eq!(s.pad_release(false), Decision::None);
        // O ponteiro (ou o centro da tela) chega: a direção e a soltura valem na hora.
        assert_eq!(s.enter((300.0, 300.0)), Decision::Selected(vec![0]));
    }
    #[test]
    fn pad_confirm_and_shortcut_before_the_menu_is_placed_apply_when_it_appears() {
        // O analógico direito vira um `A` 30 ms depois de apontar, e o menu só ganha centro
        // ~300 ms depois de abrir: o `A` não pode se perder no meio do caminho.
        let mut s = Session::new(test_menu(), OpenMode::HeldButton);
        s.pad = true;
        s.pad_aim(0.0, -0.8, AimSource::Left);
        assert_eq!(s.pad_confirm(), Decision::None);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Selected(vec![0]));
        // O botão de atalho idem.
        let mut menu = test_menu();
        menu.items[2].pad_button = Some(0x133);
        let mut s = Session::new(menu, OpenMode::HeldButton);
        s.pad = true;
        assert_eq!(s.pad_shortcut(0x133), Decision::None);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Selected(vec![2]));
    }
    #[test]
    fn pad_session_ignores_pointer_jitter() {
        let mut s = pad_session(test_menu());
        s.pad_aim(0.0, -0.8, AimSource::Left);
        assert_eq!(s.selection(), Hit::Item(0));
        // Um esbarrão no mouse não desfaz a mira do controle.
        assert_eq!(s.motion((301.0, 300.0)), Decision::None);
        assert_eq!(s.selection(), Hit::Item(0));
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![0]));
    }
    #[test]
    fn pad_aim_before_the_menu_is_placed_is_kept_without_a_release() {
        let mut s = Session::new(test_menu(), OpenMode::HeldButton);
        s.pad = true;
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.enter((300.0, 300.0)), Decision::Changed);
        assert_eq!(s.selection(), Hit::Item(1));
    }
    #[test]
    fn release_without_cursor_becomes_click_not_stale_selection() {
        let mut s = session(OpenMode::HeldButton);
        s.cursor = Some((200.0, -2000.0));
        s.cursor = None; // wl_pointer.leave
        assert_eq!(s.release(), Decision::Changed);
        assert_eq!(s.mode, OpenMode::Click);
    }
    #[test]
    fn description_box_is_pushed_inside_the_screen() {
        let screen = Some((1920.0, 1080.0));
        // Cabe: fica onde pediu.
        assert_eq!(
            fit_box((100.0, 200.0), (250.0, 40.0), screen),
            (100.0, 200.0)
        );
        // Passa da direita e de baixo: encosta na folga.
        assert_eq!(
            fit_box((1800.0, 1070.0), (250.0, 40.0), screen),
            (1920.0 - 250.0 - EDGE_MARGIN, 1080.0 - 40.0 - EDGE_MARGIN)
        );
        // Passa da esquerda e de cima.
        assert_eq!(
            fit_box((-30.0, -5.0), (250.0, 40.0), screen),
            (EDGE_MARGIN, EDGE_MARGIN)
        );
        // Tela menor que a caixa: centrada.
        assert_eq!(
            fit_box((0.0, 0.0), (300.0, 40.0), Some((200.0, 100.0))).0,
            -50.0
        );
        // Sem tela conhecida: como pediu.
        assert_eq!(fit_box((5.0, 6.0), (1.0, 1.0), None), (5.0, 6.0));
    }

    #[test]
    fn description_of_the_item_at_the_edge_stays_on_screen() {
        // Menu encostado na direita (deslocado por `fit_center`), item da direita em foco.
        let bounds = Some((1920.0, 1080.0));
        let (cx, cy) = fit_center((1915.0, 540.0), bounds, menu_extent(8));
        let size = (260.0, 52.0);
        let (ox, oy) = description_offset(8, 2, (size.0 as f32, size.1 as f32));
        let (x, y) = fit_box((cx + f64::from(ox), cy + f64::from(oy)), size, bounds);
        assert!(x >= EDGE_MARGIN && x + size.0 <= 1920.0 - EDGE_MARGIN);
        assert!(y >= EDGE_MARGIN && y + size.1 <= 1080.0 - EDGE_MARGIN);
    }

    #[test]
    fn blit_over_composes_on_top_of_the_canvas() {
        // Canvas 2×1 ARGB (BGRA em memória): azul opaco. Fonte RGBA pré-multiplicada: um pixel
        // vermelho opaco e um transparente.
        let mut canvas = vec![255, 0, 0, 255, 255, 0, 0, 255];
        let tile = [255, 0, 0, 255, 0, 0, 0, 0];
        let rect = Rect {
            x: 0,
            y: 0,
            w: 2,
            h: 1,
        };
        blit_over(&tile, 2, (0, 0), &mut canvas, 2, rect);
        assert_eq!(canvas, [0, 0, 255, 255, 255, 0, 0, 255]);
        // Meio transparente: metade de cada.
        let mut canvas = vec![254, 0, 0, 255];
        blit_over(
            &[128, 0, 0, 128],
            1,
            (0, 0),
            &mut canvas,
            1,
            Rect { w: 1, ..rect },
        );
        assert_eq!(canvas, [127, 0, 128, 255]);
    }

    #[test]
    fn rect_union_and_clip() {
        let a = Rect {
            x: -10,
            y: 5,
            w: 20,
            h: 20,
        };
        assert_eq!(
            a.clip(100, 100),
            Some(Rect {
                x: 0,
                y: 5,
                w: 10,
                h: 20
            })
        );
        assert_eq!(a.clip(5, 5), None);
        let b = Rect {
            x: 50,
            y: 0,
            w: 10,
            h: 10,
        };
        assert_eq!(
            a.union(b),
            Rect {
                x: -10,
                y: 0,
                w: 70,
                h: 25
            }
        );
    }
    #[test]
    fn blit_touches_only_the_tile_rect_and_swaps_channels() {
        let (w, h, side) = (6, 6, 2);
        let tile = [1u8, 2, 3, 4].repeat((side * side) as usize);
        let mut canvas = vec![0u8; (w * h * 4) as usize];
        let rect = Rect {
            x: 2,
            y: 3,
            w: 2,
            h: 2,
        };
        blit_tile(&tile, side, (2, 3), &mut canvas, w, rect);
        let touched = canvas
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| **p != [0, 0, 0, 0])
            .count();
        assert_eq!(touched, 4);
        let at = ((3 * w + 2) * 4) as usize;
        assert_eq!(&canvas[at..at + 4], &[3, 2, 1, 4]);
        clear_rect(&mut canvas, w, rect);
        assert!(canvas.iter().all(|b| *b == 0));
    }
    #[test]
    fn blit_with_partially_offscreen_origin_reads_the_right_source_pixels() {
        let (w, h, side) = (4, 4, 4);
        let tile: Vec<u8> = (0..side * side)
            .flat_map(|i| [i as u8, 0, 0, 255])
            .collect();
        let mut canvas = vec![0u8; (w * h * 4) as usize];
        let rect = Rect {
            x: -2,
            y: -1,
            w: side,
            h: side,
        }
        .clip(w, h)
        .expect("visível");
        blit_tile(&tile, side, (-2, -1), &mut canvas, w, rect);
        // pixel (0,0) do canvas vem do pixel (2,1) do tile = índice 6
        assert_eq!(canvas[2], 6);
    }
    #[test]
    fn icon_loader_answers_through_the_wake_fd_without_blocking() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("verde.svg");
        std::fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#0f0"/></svg>"##,
        )
        .expect("svg");
        let name = path.to_string_lossy().into_owned();
        let (wake, mut read) = UnixStream::pair().expect("par");
        wake.set_nonblocking(true).expect("não bloqueante");
        read.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("prazo");
        let mut loader = IconLoader::new(wake);
        // Primeiro quadro: sem ícone, pedido enviado uma única vez.
        assert!(loader.lookup(&name, 16).is_none());
        assert!(loader.lookup(&name, 16).is_none());
        assert_eq!(loader.pending.len(), 1);
        let mut byte = [0u8; 1];
        read.read_exact(&mut byte)
            .expect("thread de ícones acordou o laço");
        assert!(loader.drain());
        assert!(loader.pending.is_empty());
        let icon = loader.lookup(&name, 16).expect("ícone pronto");
        assert_eq!((icon.width(), icon.height()), (16, 16));
        // Ausência também fica em cache, sem novo pedido.
        assert!(loader.lookup("/nao/existe.svg", 16).is_none());
        read.read_exact(&mut byte).expect("resposta da ausência");
        assert!(loader.drain());
        assert!(loader.lookup("/nao/existe.svg", 16).is_none());
        assert!(loader.pending.is_empty());
    }

    fn op(id: u64, label: &'static str, near: bool, since: Instant) -> PillOp {
        PillOp {
            id,
            label: Cow::Borrowed(label),
            near,
            since,
            notice_until: None,
            info: false,
            swatch: None,
            recording: false,
            level: None,
            choice: None,
            theme: None,
            offer: None,
        }
    }
    fn notice(id: u64, text: &str, since: Instant) -> PillOp {
        PillOp {
            id,
            label: Cow::Owned(text.to_owned()),
            near: true,
            since,
            notice_until: Some(since + PILL_NOTICE),
            info: false,
            swatch: None,
            recording: false,
            level: None,
            choice: None,
            theme: None,
            offer: None,
        }
    }
    #[test]
    fn failure_notice_shows_at_once_then_leaves_on_its_own() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        ops.begin(op(1, "Corrigindo…", true, t0));
        let t1 = t0 + Duration::from_secs(3);
        ops.end(1);
        ops.begin(notice(
            2,
            "Não deu para corrigir: a IA mudou demais o texto",
            t1,
        ));
        // Sem o atraso de 150 ms: a falha aparece já.
        assert_eq!(ops.shown(t1).map(|o| o.id), Some(2));
        assert_eq!(ops.next_deadline(t1), Some(t1 + PILL_NOTICE));
        ops.expire(t1 + PILL_NOTICE - Duration::from_millis(1));
        assert_eq!(
            ops.shown(t1 + Duration::from_secs(2)).map(|o| o.id),
            Some(2)
        );
        ops.expire(t1 + PILL_NOTICE);
        assert!(ops.shown(t1 + PILL_NOTICE).is_none());
        assert_eq!(
            ops.next_deadline(t1 + PILL_NOTICE),
            None,
            "sem timer depois"
        );
        // Um aviso novo substitui o anterior; um trabalho novo passa na frente depois do atraso.
        ops.begin(notice(3, "a", t1));
        ops.begin(notice(4, "b", t1));
        assert_eq!(ops.ops.len(), 1);
        ops.begin(op(5, "Traduzindo…", true, t1));
        assert_eq!(ops.shown(t1).map(|o| o.id), Some(4));
        assert_eq!(ops.shown(t1 + PILL_DELAY).map(|o| o.id), Some(5));
    }
    type Outcomes = Arc<std::sync::Mutex<Vec<PillOutcome>>>;

    fn offer_op(id: u64, since: Instant, ttl: Duration) -> (PillOp, Outcomes) {
        let seen = Outcomes::default();
        let log = seen.clone();
        let offer = Offer::new(ttl, move |o| log.lock().expect("lock").push(o));
        (
            offer.into_op(id, "Colar o próximo · 2/3".into(), since, None),
            seen,
        )
    }

    #[test]
    fn oferta_aparece_na_hora_vive_o_proprio_prazo_e_avisa_que_venceu() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        let ttl = PILL_MAX * 2;
        let (op, seen) = offer_op(1, t0, ttl);
        ops.begin(op);
        assert_eq!(ops.shown(t0).map(|o| o.id), Some(1));
        assert_eq!(ops.next_deadline(t0), Some(t0 + ttl));
        ops.expire(t0 + PILL_MAX + Duration::from_secs(1));
        assert_eq!(ops.ops.len(), 1, "a oferta não usa o prazo dos trabalhos");
        ops.expire(t0 + ttl);
        assert!(ops.ops.is_empty());
        assert_eq!(*seen.lock().expect("lock"), [PillOutcome::Expired]);
    }

    #[test]
    fn clique_responde_uma_vez_e_o_x_dispensa() {
        let t0 = Instant::now();
        for (x, wanted) in [(10.0, PillOutcome::Action), (195.0, PillOutcome::Dismiss)] {
            let mut ops = PillOps::default();
            let (op, seen) = offer_op(1, t0, PILL_MAX);
            ops.begin(op);
            ops.click(1, pill_click(x, 200.0));
            ops.click(1, pill_click(x, 200.0));
            assert!(ops.ops.is_empty());
            assert_eq!(*seen.lock().expect("lock"), [wanted]);
        }
    }

    #[test]
    fn clique_processado_depois_do_prazo_so_expira() {
        let now = Instant::now();
        let ttl = Duration::from_secs(2);
        let mut ops = PillOps::default();
        let (op, seen) = offer_op(1, now - ttl, ttl);
        ops.begin(op);
        ops.click(1, PillOutcome::Action);
        assert!(ops.ops.is_empty());
        assert_eq!(*seen.lock().unwrap(), [PillOutcome::Expired]);
    }

    #[test]
    fn oferta_nova_ou_guarda_solta_largam_o_callback_sem_chamar() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        let (first, a) = offer_op(1, t0, PILL_MAX);
        let (second, b) = offer_op(2, t0, PILL_MAX);
        ops.begin(first);
        ops.begin(second);
        assert_eq!(Arc::strong_count(&a), 1, "o que o callback guardava sumiu");
        ops.begin(notice(3, "aviso", t0));
        assert_eq!(ops.ops.len(), 2, "o aviso não derruba a oferta");
        ops.clear_works();
        assert_eq!(ops.ops.len(), 1, "a recarga mantém a oferta");
        ops.end(2);
        assert_eq!(Arc::strong_count(&b), 1);
        assert!(a.lock().expect("lock").is_empty() && b.lock().expect("lock").is_empty());
    }

    #[test]
    fn offer_vai_pelo_canal_e_a_guarda_encerra() {
        let (commands, rx) = mpsc::channel();
        let (wake, _read) = UnixStream::pair().expect("par");
        wake.set_nonblocking(true).expect("não bloqueante");
        let pill = PillHandle {
            commands,
            wake: Arc::new(wake),
            theme: None,
        };
        let guard = pill.offer("Colar o próximo · 2/3", PILL_MAX, |_| {});
        let Ok(Command::PillOffer { id, label, .. }) = rx.try_recv() else {
            panic!("faltou a oferta");
        };
        assert_eq!(label, "Colar o próximo · 2/3");
        drop(guard);
        assert!(matches!(rx.try_recv(), Ok(Command::PillEnd(end)) if end == id));
    }
    #[test]
    fn notice_goes_through_the_channel_with_a_fresh_id() {
        let (commands, rx) = mpsc::channel();
        let (wake, _read) = UnixStream::pair().expect("par");
        wake.set_nonblocking(true).expect("não bloqueante");
        let pill = PillHandle {
            commands,
            wake: Arc::new(wake),
            theme: None,
        };
        pill.notice("Não deu para traduzir: a IA demorou demais", true);
        let Ok(Command::PillNotice {
            text, near, info, ..
        }) = rx.try_recv()
        else {
            panic!("faltou o aviso");
        };
        assert_eq!(text, "Não deu para traduzir: a IA demorou demais");
        assert!(near);
        assert!(!info);
        pill.info("3 linhas · 5 palavras · 30 caracteres", true);
        let Ok(Command::PillNotice { text, info, .. }) = rx.try_recv() else {
            panic!("faltou o aviso informativo");
        };
        assert_eq!(text, "3 linhas · 5 palavras · 30 caracteres");
        assert!(info);
        pill.color("#3DAEE9 copiado", [0x3D, 0xAE, 0xE9], true);
        let Ok(Command::PillNotice {
            text, info, swatch, ..
        }) = rx.try_recv()
        else {
            panic!("faltou o resultado do conta-gotas");
        };
        assert_eq!(text, "#3DAEE9 copiado");
        assert!(info);
        assert_eq!(swatch, Some([0x3D, 0xAE, 0xE9]));
    }
    #[test]
    fn each_job_keeps_its_own_pill_theme_when_interleaved() {
        let (commands, rx) = mpsc::channel();
        let (wake, _read) = UnixStream::pair().expect("par");
        wake.set_nonblocking(true).expect("não bloqueante");
        let pill = PillHandle {
            commands,
            wake: Arc::new(wake),
            theme: None,
        };
        // O lote nasce numa gaveta cyberpunk; outra ação começa numa gaveta jellykit antes de
        // ele terminar; o aviso de conclusão do lote ainda sai em cyberpunk.
        let files = pill.with_theme(Some("cyberpunk".into()));
        let batch = files.begin("Processando arquivos…", true);
        let text = pill.with_theme(Some("jellykit".into()));
        let busy = text.begin("Corrigindo…", true);
        files.info("2 arquivos criados", true);
        drop(batch);
        text.notice("Não deu para corrigir", true);
        drop(busy);
        pill.info("geral", false);
        let themes: Vec<Option<String>> = rx
            .try_iter()
            .filter_map(|c| match c {
                Command::PillBegin { theme, .. } | Command::PillNotice { theme, .. } => Some(theme),
                _ => None,
            })
            .collect();
        let named = |t: &str| Some(t.to_owned());
        assert_eq!(
            themes,
            [
                named("cyberpunk"),
                named("jellykit"),
                named("cyberpunk"),
                named("jellykit"),
                None
            ]
        );
    }
    #[test]
    fn pill_sits_below_right_of_the_choice_and_always_on_screen() {
        let screen = Some((1920.0, 1080.0));
        let size = (160.0, 36.0);
        // Longe das bordas: 24 px para baixo e para a direita.
        assert_eq!(pill_origin((500.0, 400.0), screen, size), (524, 424));
        for p in [
            (0.0, 0.0),
            (1919.0, 0.0),
            (0.0, 1079.0),
            (1919.0, 1079.0),
            (1900.0, 540.0),
            (960.0, 1070.0),
            (-50.0, 5000.0),
        ] {
            let (x, y) = pill_origin(p, screen, size);
            let (x, y) = (f64::from(x), f64::from(y));
            assert!(x >= EDGE_MARGIN && y >= EDGE_MARGIN, "{p:?} -> {x},{y}");
            assert!(
                x + size.0 + EDGE_MARGIN <= 1920.0 && y + size.1 + EDGE_MARGIN <= 1080.0,
                "{p:?} -> {x},{y}"
            );
        }
        // Tela menor que a pílula: centrada. Sem tamanho de tela: só o deslocamento.
        assert_eq!(pill_origin((10.0, 10.0), Some((100.0, 30.0)), size), (0, 0));
        assert_eq!(
            pill_origin((60.0, 10.0), Some((200.0, 40.0)), size),
            (32, 2)
        );
        assert_eq!(pill_origin((-100.0, 7.0), None, size), (0, 31));
    }
    #[test]
    fn pill_appears_only_after_the_delay_and_shows_the_latest_job() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        assert!(ops.shown(t0).is_none());
        assert_eq!(ops.next_deadline(t0), None, "sem trabalho, sem timer");
        ops.begin(op(1, "Corrigindo…", true, t0));
        assert!(ops.shown(t0 + Duration::from_millis(149)).is_none());
        assert_eq!(ops.next_deadline(t0), Some(t0 + PILL_DELAY));
        assert_eq!(
            ops.shown(t0 + PILL_DELAY).map(|o| o.label.as_ref()),
            Some("Corrigindo…")
        );
        // Um segundo trabalho só toma a pílula depois do atraso dele.
        let t1 = t0 + Duration::from_secs(1);
        ops.begin(op(2, "Processando arquivos…", true, t1));
        assert_eq!(ops.shown(t1).map(|o| o.id), Some(1));
        assert_eq!(ops.shown(t1 + PILL_DELAY).map(|o| o.id), Some(2));
        ops.end(2);
        assert_eq!(ops.shown(t1 + PILL_DELAY).map(|o| o.id), Some(1));
        ops.end(1);
        ops.end(1);
        assert!(ops.shown(t1 + PILL_DELAY).is_none());
        assert_eq!(ops.next_deadline(t1), None);
    }
    #[test]
    fn pill_guard_ends_the_job_on_drop_and_on_panic() {
        let (commands, rx) = mpsc::channel();
        let (wake, mut read) = UnixStream::pair().expect("par");
        wake.set_nonblocking(true).expect("não bloqueante");
        let pill = PillHandle {
            commands,
            wake: Arc::new(wake),
            theme: None,
        };
        let guard = pill.begin("Lendo texto…", true);
        let Ok(Command::PillBegin {
            id, label, near, ..
        }) = rx.try_recv()
        else {
            panic!("faltou o começo");
        };
        assert_eq!((label, near), ("Lendo texto…", true));
        let mut byte = [0u8; 1];
        read.read_exact(&mut byte).expect("acordou o overlay");
        drop(guard);
        assert!(matches!(rx.try_recv(), Ok(Command::PillEnd(end)) if end == id));
        // Pânico com a guarda viva: ela cai no unwind e a pílula some.
        let p = pill.clone();
        let _ = std::panic::catch_unwind(move || {
            let _guard = p.begin("Processando arquivos…", true);
            panic!("pânico de teste");
        });
        assert!(matches!(rx.try_recv(), Ok(Command::PillBegin { .. })));
        assert!(matches!(rx.try_recv(), Ok(Command::PillEnd(_))));
        // Gravação: no centro de baixo, com a cor própria, e também cai com a guarda.
        let guard = pill.begin_recording("Gravando…");
        let Ok(Command::PillBegin {
            id,
            label,
            near,
            recording,
            ..
        }) = rx.try_recv()
        else {
            panic!("faltou o começo da gravação");
        };
        assert_eq!((label, near, recording), ("Gravando…", false, true));
        assert!(
            guard._meter.is_some(),
            "com o overlay, a gravação abre o medidor"
        );
        drop(guard);
        assert!(matches!(rx.try_recv(), Ok(Command::PillEnd(end)) if end == id));
        // Sem o overlay, começar e terminar não falham, e a gravação não abre o microfone.
        drop(rx);
        drop(pill.begin("Corrigindo…", false));
        let orphan = pill.begin_recording("Gravando…");
        assert!(orphan._meter.is_none());
    }
    #[test]
    fn recording_pill_expires_at_the_hard_deadline_when_the_end_is_lost() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        ops.begin(PillOp {
            recording: true,
            ..op(9, "Gravando…", false, t0)
        });
        let shown = ops.shown(t0 + PILL_DELAY).cloned();
        assert!(shown.is_some_and(|o| o.recording && !o.near));
        assert_eq!(ops.next_deadline(t0 + PILL_DELAY), Some(t0 + PILL_MAX));
        // O fim (LONG_END) nunca chegou: no prazo duro a pílula some sozinha.
        ops.expire(t0 + PILL_MAX);
        assert!(ops.shown(t0 + PILL_MAX).is_none());
        assert_eq!(ops.next_deadline(t0 + PILL_MAX), None);
    }
    #[test]
    fn fast_job_never_shows_the_pill() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        ops.begin(op(7, "Traduzindo…", true, t0));
        ops.end(7);
        assert!(ops.shown(t0 + Duration::from_secs(1)).is_none());
    }
    #[test]
    fn pill_hides_itself_after_the_hard_deadline() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        ops.begin(op(1, "Resumindo…", true, t0));
        let before = t0 + PILL_MAX - Duration::from_millis(1);
        ops.expire(before);
        assert!(ops.shown(before).is_some());
        assert_eq!(ops.next_deadline(t0 + PILL_DELAY), Some(t0 + PILL_MAX));
        ops.expire(t0 + PILL_MAX);
        assert!(ops.shown(t0 + PILL_MAX).is_none());
        assert_eq!(ops.next_deadline(t0 + PILL_MAX), None);
    }
    #[test]
    fn overdue_pill_keeps_a_deadline_until_expired_even_without_frames() {
        let t0 = Instant::now();
        let mut ops = PillOps::default();
        ops.begin(op(1, "Resumindo…", true, t0));
        let now = t0 + PILL_MAX + Duration::from_millis(1);
        assert_eq!(ops.next_deadline(now), Some(t0 + PILL_MAX));
        assert_eq!(poll_timeout_ms(ops.next_deadline(now), now), 0);
        ops.expire(now);
        assert_eq!(ops.next_deadline(now), None);
    }

    #[test]
    fn pill_goes_near_a_recent_choice_else_to_the_bottom() {
        let t0 = Instant::now();
        let choice = Choice {
            output: None,
            point: (500.0, 400.0),
            bounds: Some((1920.0, 1080.0)),
            at: t0,
        };
        let size = (160.0, 36.0);
        let with = |mut o: PillOp| {
            o.choice = Some(choice.clone());
            o
        };
        let near = with(op(1, "Corrigindo…", true, t0 + Duration::from_millis(30)));
        assert_eq!(pill_place(&near, None, size).1, PillPlace::Near((524, 424)));
        // Escolha velha, ditado (sem `near`) ou nenhuma escolha: embaixo.
        let late = with(op(
            2,
            "Corrigindo…",
            true,
            t0 + PILL_CHOICE_TTL + Duration::from_secs(1),
        ));
        assert_eq!(pill_place(&late, None, size).1, PillPlace::Bottom);
        let dictation = with(op(3, "Reescrevendo ditado…", false, t0));
        assert_eq!(pill_place(&dictation, None, size).1, PillPlace::Bottom);
        let no_choice = op(4, "Corrigindo…", true, t0);
        assert_eq!(pill_place(&no_choice, None, size).1, PillPlace::Bottom);
    }

    #[test]
    fn each_job_keeps_its_own_anchor() {
        // Tarefa A escolhida em (500, 400); tarefa B em (1200, 700) logo depois. Quando B
        // termina, a pílula de A volta no lugar de A, não no de B.
        let t0 = Instant::now();
        let at = |x, y, t| Choice {
            output: None,
            point: (x, y),
            bounds: Some((1920.0, 1080.0)),
            at: t,
        };
        let size = (160.0, 36.0);
        let mut ops = PillOps::default();
        let mut a = op(1, "Corrigindo…", true, t0);
        a.choice = Some(at(500.0, 400.0, t0));
        ops.begin(a);
        let t1 = t0 + Duration::from_secs(2);
        let mut b = op(2, "Traduzindo…", true, t1);
        b.choice = Some(at(1200.0, 700.0, t1));
        ops.begin(b);
        let now = t1 + PILL_DELAY;
        let shown = ops.shown(now).expect("B aparece");
        assert_eq!(
            pill_place(shown, None, size).1,
            PillPlace::Near((1224, 724))
        );
        ops.end(2);
        let shown = ops.shown(now).expect("A volta");
        assert_eq!(shown.id, 1);
        assert_eq!(pill_place(shown, None, size).1, PillPlace::Near((524, 424)));
    }
    #[test]
    fn poll_has_no_timeout_when_closed_and_rounds_up_when_pending() {
        let now = Instant::now();
        assert_eq!(poll_timeout_ms(None, now), -1);
        assert_eq!(poll_timeout_ms(Some(now), now), 0);
        assert_eq!(
            poll_timeout_ms(Some(now + Duration::from_micros(1500)), now),
            2
        );
    }
    /// Quadro do meio da fusão de `from` para `to` (tema e modo do fundo, como o overlay os
    /// recebe em [`OverlayHandle::set_themes`]), e o centro do tile.
    fn fused_midway(
        from: (&str, toolbox_core::theme::BackdropMode),
        to: (&str, toolbox_core::theme::BackdropMode),
    ) -> (tiny_skia::Pixmap, u32, bool) {
        use toolbox_core::theme::VariantLetter;
        use toolbox_radial::{FusionBlur, FusionLevel, FusionScratch, compose_fusion};
        let catalog = toolbox_radial::builtin_catalog();
        let skin = |(name, mode): (&str, toolbox_core::theme::BackdropMode)| {
            let mut skin = Skin::new(catalog.resolve(name).expect("tema pronto"));
            skin.set_backdrop(mode, VariantLetter::A);
            // Sem o loop, que anima no centro: aqui só interessam o fundo e as formas.
            skin.set_motion_loop(false);
            skin.set_backdrop_apart(true);
            skin
        };
        let from = skin(from);
        let to = skin(to);
        let geometry = layout(8, 1.0);
        let side = (geometry.center.0 * 2.0).ceil() as u32;
        let labels = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let icons = [None; 8];
        let level = |skin: &Skin| {
            let mut body = tiny_skia::Pixmap::new(side, side).expect("tile");
            let frame = MenuFrame {
                since_open_ms: skin.open_animation_ms(8) + 1.0,
                ..MenuFrame::default()
            };
            skin.render_menu_frame(
                &mut body.as_mut(),
                &geometry,
                &labels,
                &icons,
                None,
                None,
                frame,
            );
            let mut backdrop = tiny_skia::Pixmap::new(side, side).expect("tile");
            let has = skin.render_backdrop(&mut backdrop.as_mut(), &geometry);
            (body, backdrop, has)
        };
        let (old_body, old_backdrop, old_has) = level(&from);
        let (new_body, new_backdrop, new_has) = level(&to);
        let look = toolbox_radial::fusion_look(180.0, 360.0).expect("no meio");
        let mut canvas = tiny_skia::Pixmap::new(side, side).expect("quadro");
        let (mut old_blur, mut new_blur) = (FusionBlur::default(), FusionBlur::default());
        compose_fusion(
            &mut canvas.as_mut(),
            FusionLevel {
                backdrop: Some(old_backdrop.as_ref()),
                body: old_blur.body(old_body.as_ref(), look.out_blur, 1.0),
                size: (side, side),
                origin: (0, 0),
            },
            FusionLevel {
                backdrop: Some(new_backdrop.as_ref()),
                body: new_blur.body(new_body.as_ref(), look.in_blur, 1.0),
                size: (side, side),
                origin: (0, 0),
            },
            &look,
            &mut FusionScratch::default(),
        );
        let c = geometry.center.0.round() as u32;
        (canvas, c, old_has && new_has)
    }
    #[test]
    fn fusion_between_anel_and_pilulas_never_draws_a_disc() {
        use toolbox_core::theme::BackdropMode::{Anel, Pilulas};
        // Com fundo nos dois lados; e do disco do Blocos para a moldura do Bege, que têm o
        // prato no anel (`ring.style` disc e panel): fora do modo disco, ele também não vale.
        for (from, to) in [
            (("pixel", Anel), ("fosforo", Pilulas)),
            (("blocos", Pilulas), ("bege", Anel)),
            (("bege", Anel), ("blocos", Pilulas)),
        ] {
            let (canvas, c, both) = fused_midway(from, to);
            let what = format!("{from:?} -> {to:?}");
            assert!(both, "{what}: os dois modos desenham algo");
            let alpha = |x: u32, y: u32| canvas.pixel(x, y).map_or(0, |p| p.alpha());
            assert_eq!(alpha(c, c), 0, "{what}: centro na mistura");
            // Nem dentro do anel, entre o centro e a faixa.
            assert_eq!(alpha(c, c - 60), 0, "{what}: dentro do anel");
        }
    }

    #[test]
    fn key_selects_item_in_any_drawer_while_menu_open() {
        use smithay_client_toolkit::seat::keyboard::{Keysym, Modifiers};
        use toolbox_core::Action;

        let mut deep_leaf = test_menu().items[0].clone();
        deep_leaf.label = "Colar".into();
        deep_leaf.key = Some("v".into());
        deep_leaf.action = Some(Action::Keys {
            combo: "ctrl+v".into(),
        });
        let mut f_leaf = test_menu().items[0].clone();
        f_leaf.label = "Busca".into();
        f_leaf.key = Some("F3".into());
        let menu = Menu {
            items: vec![
                MenuItem {
                    label: "Raiz".into(),
                    icon: None,
                    action: Some(Action::Keys {
                        combo: "ctrl+c".into(),
                    }),
                    items: vec![],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: Some("c".into()),
                    pad_button: None,
                },
                MenuItem {
                    label: "Editar".into(),
                    icon: None,
                    action: None,
                    items: vec![f_leaf, deep_leaf],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                },
            ],
        };
        let none = Modifiers::default();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };

        // Com o botão segurado na raiz, apertar 'v' escolhe o item [1, 1] direto da gaveta.
        let mut s = Session::new(menu.clone(), OpenMode::HeldButton);
        s.enter((400.0, 400.0));
        // Tecla com modificador é ignorada.
        assert_eq!(
            key_for_session(Some(&mut s), Keysym::v, &ctrl),
            Decision::None
        );
        // Tecla sem modificador escolhe o item dentro da gaveta sem precisar abri-la.
        assert_eq!(
            key_for_session(Some(&mut s), Keysym::v, &none),
            Decision::Selected(vec![1, 1])
        );

        // Tecla F3 também encontra o item dentro da gaveta.
        let mut s2 = Session::new(menu.clone(), OpenMode::HeldButton);
        s2.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(Some(&mut s2), Keysym::F3, &none),
            Decision::Selected(vec![1, 0])
        );

        // Esc fecha o menu sem escolher.
        let mut s3 = Session::new(menu, OpenMode::HeldButton);
        s3.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(Some(&mut s3), Keysym::Escape, &none),
            Decision::Cancelled
        );
    }

    #[test]
    fn overlay_matches_combo_with_modifiers() {
        use smithay_client_toolkit::seat::keyboard::{Keysym, Modifiers};

        let mut combo_leaf = test_menu().items[0].clone();
        combo_leaf.label = "Especial".into();
        combo_leaf.key = Some("ctrl+shift+d".into());

        let mut space_leaf = test_menu().items[1].clone();
        space_leaf.label = "Espaço".into();
        space_leaf.key = Some("Alt+Space".into());

        let mut arrow_leaf = test_menu().items[0].clone();
        arrow_leaf.label = "Cima".into();
        arrow_leaf.key = Some("Ctrl+Up".into());

        let mut enter_leaf = test_menu().items[1].clone();
        enter_leaf.label = "Confirmar".into();
        enter_leaf.key = Some("Shift+Enter".into());

        let mut single_leaf = test_menu().items[0].clone();
        single_leaf.label = "Letra".into();
        single_leaf.key = Some("d".into());

        let menu = Menu {
            items: vec![
                single_leaf,
                space_leaf,
                arrow_leaf,
                enter_leaf,
                MenuItem {
                    label: "Gaveta".into(),
                    icon: None,
                    action: None,
                    items: vec![combo_leaf],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                },
            ],
        };

        let none = Modifiers::default();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };

        // Ctrl+Shift+D (com Keysym::D entregue pelo XKB quando Shift está segurado) casa o item
        // dentro da gaveta [4, 0], e não o item `d` da raiz.
        let mut s = Session::new(menu.clone(), OpenMode::HeldButton);
        s.enter((400.0, 400.0));
        // Só Ctrl+D não casa nem `d` nem `Ctrl+Shift+D`.
        assert_eq!(
            key_for_session(Some(&mut s), Keysym::d, &ctrl),
            Decision::None
        );
        assert_eq!(
            key_for_session(Some(&mut s), Keysym::D, &ctrl_shift),
            Decision::Selected(vec![4, 0])
        );

        // Letra sozinha continua casando o item `d`.
        let mut s_single = Session::new(menu.clone(), OpenMode::HeldButton);
        s_single.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(Some(&mut s_single), Keysym::d, &none),
            Decision::Selected(vec![0])
        );

        // Alt+Space, Ctrl+Up e Shift+Enter casam os respectivos itens.
        let mut s_space = Session::new(menu.clone(), OpenMode::HeldButton);
        s_space.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(Some(&mut s_space), Keysym::space, &alt),
            Decision::Selected(vec![1])
        );

        let mut s_up = Session::new(menu.clone(), OpenMode::HeldButton);
        s_up.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(Some(&mut s_up), Keysym::Up, &ctrl),
            Decision::Selected(vec![2])
        );

        let mut s_enter = Session::new(menu.clone(), OpenMode::HeldButton);
        s_enter.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(Some(&mut s_enter), Keysym::Return, &shift),
            Decision::Selected(vec![3])
        );

        // Tab nunca dispara item (com ou sem modificador) e Esc sempre fecha o menu.
        let mut s_tab = Session::new(menu, OpenMode::HeldButton);
        s_tab.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(Some(&mut s_tab), Keysym::Tab, &none),
            Decision::None
        );
        assert_eq!(
            key_for_session(Some(&mut s_tab), Keysym::Tab, &ctrl),
            Decision::None
        );
        assert_eq!(
            key_for_session(Some(&mut s_tab), Keysym::Escape, &ctrl),
            Decision::Cancelled
        );
    }

    #[test]
    fn fullscreen_menu_never_takes_the_keyboard_from_the_game() {
        // Jogo ou vídeo em tela cheia: o menu aberto e com o ponteiro dentro não pede teclado.
        assert_eq!(
            keyboard_interactivity_for(true, true, true),
            KeyboardInteractivity::None
        );
        // Fora de tela cheia nada muda.
        assert_eq!(
            keyboard_interactivity_for(true, true, false),
            KeyboardInteractivity::Exclusive
        );
    }

    #[test]
    fn keyboard_focus_only_while_menu_open() {
        use smithay_client_toolkit::seat::keyboard::{Keysym, Modifiers};

        // Menu fechado ou antes da entrada do ponteiro: sem foco de teclado.
        assert_eq!(
            keyboard_interactivity_for(false, false, false),
            KeyboardInteractivity::None
        );
        assert_eq!(
            keyboard_interactivity_for(true, false, false),
            KeyboardInteractivity::None
        );
        // Menu aberto na saída do cursor: pede foco de teclado.
        assert_eq!(
            keyboard_interactivity_for(true, true, false),
            KeyboardInteractivity::Exclusive
        );
        // Ao fechar (sessão encerrada, mesmo animando): volta para None.
        assert_eq!(
            keyboard_interactivity_for(false, true, false),
            KeyboardInteractivity::None
        );

        // Com o menu fechado (`None`), nenhuma tecla dispara nada.
        let none = Modifiers::default();
        assert_eq!(key_for_session(None, Keysym::c, &none), Decision::None);
        assert_eq!(key_for_session(None, Keysym::F1, &none), Decision::None);
        assert_eq!(key_for_session(None, Keysym::Escape, &none), Decision::None);
    }

    #[test]
    fn volume_items_keep_menu_open_and_repeat() {
        use toolbox_core::{Action, MediaOp};

        let vol = |label: &str, op: MediaOp, key: &str| MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::Media { op }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: Some(key.into()),
            pad_button: None,
        };
        let menu = Menu {
            items: vec![
                vol("Vol +", MediaOp::VolumeUp, "u"),
                vol("Vol -", MediaOp::VolumeDown, "d"),
                test_menu().items[0].clone(),
                test_menu().items[1].clone(),
            ],
        };
        assert!(
            Action::Media {
                op: MediaOp::VolumeUp
            }
            .stays_open_in_menu()
        );
        assert!(
            Action::Media {
                op: MediaOp::VolumeDown
            }
            .stays_open_in_menu()
        );
        assert!(
            !Action::Media {
                op: MediaOp::PlayPause
            }
            .stays_open_in_menu()
        );

        // Em modo clique: clicar em Vol + dispara sem fechar, acende o pulso e permite clicar
        // de novo; clicar fora fecha.
        let mut s = Session::new(menu.clone(), OpenMode::Click);
        s.enter((400.0, 400.0));
        // Item 0 fica no topo (y < center.y).
        s.cursor = Some((400.0, 300.0));
        assert_eq!(
            s.click(0x110),
            Decision::Triggered {
                path: vec![0],
                action: None
            }
        );
        let mut skin = Skin::new(Theme::toolbox());
        let pulse_dur = skin.pulse_ms();
        assert!(pulse_dur > 0.0);
        let pulse = s.active_pulse(Instant::now(), pulse_dur);
        assert!(pulse.is_some());
        let geo = layout(4, 1.0);
        let side = (geo.center.0 * 2.0).ceil() as u32;
        let labels = ["Vol +", "Vol -", "Um", "Dois"];
        let icons = [None; 4];
        let frame = MenuFrame {
            since_open_ms: skin.open_animation_ms(4) + 10.0,
            ..MenuFrame::default()
        };
        let mut still = tiny_skia::Pixmap::new(side, side).expect("tile");
        skin.set_pulse(None);
        skin.render_menu_frame(
            &mut still.as_mut(),
            &geo,
            &labels,
            &icons,
            Some(0),
            None,
            frame,
        );
        let mut pulsed = tiny_skia::Pixmap::new(side, side).expect("tile");
        skin.set_pulse(Some((0, pulse_dur * 0.5)));
        assert!(skin.menu_animating(4, Some(0), None, &frame));
        skin.render_menu_frame(
            &mut pulsed.as_mut(),
            &geo,
            &labels,
            &icons,
            Some(0),
            None,
            frame,
        );
        assert_ne!(
            still.data(),
            pulsed.data(),
            "item de volume deve piscar ao confirmar"
        );
        skin.set_pulse(None);
        assert_eq!(
            s.click(0x110),
            Decision::Triggered {
                path: vec![0],
                action: None
            }
        );
        // Clicar fora fecha o menu normalmente.
        s.cursor = Some((400.0, 100.0));
        assert_eq!(s.click(0x110), Decision::Cancelled);

        // Em modo botão segurado: tecla de Vol - dispara sem fechar, e soltar o botão fecha.
        let mut held = Session::new(menu, OpenMode::HeldButton);
        held.enter((400.0, 400.0));
        assert_eq!(
            key_for_session(
                Some(&mut held),
                smithay_client_toolkit::seat::keyboard::Keysym::d,
                &smithay_client_toolkit::seat::keyboard::Modifiers::default()
            ),
            Decision::Triggered {
                path: vec![1],
                action: None
            }
        );
        assert_eq!(held.release(), Decision::Cancelled);
    }

    #[test]
    fn wheel_over_volume_item_adjusts() {
        use toolbox_core::{Action, MediaOp};

        let vol = |label: &str, op: MediaOp| MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::Media { op }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        };
        let menu = Menu {
            items: vec![
                vol("Vol +", MediaOp::VolumeUp),
                vol("Vol -", MediaOp::VolumeDown),
                test_menu().items[0].clone(),
                test_menu().items[1].clone(),
            ],
        };
        let mut s = Session::new(menu, OpenMode::HeldButton);
        s.enter((400.0, 400.0));
        // Ponteiro sobre item 0 (Vol +, topo).
        s.cursor = Some((400.0, 300.0));
        // Roda para cima (discrete < 0) aumenta o volume.
        assert_eq!(
            s.wheel(-1, 0.0),
            Decision::Triggered {
                path: vec![0],
                action: Some(Action::Media {
                    op: MediaOp::VolumeUp
                })
            }
        );
        // Roda para baixo (discrete > 0) diminui o volume mesmo com o cursor em Vol +.
        assert_eq!(
            s.wheel(1, 0.0),
            Decision::Triggered {
                path: vec![0],
                action: Some(Action::Media {
                    op: MediaOp::VolumeDown
                })
            }
        );
        // Rolagem contínua (touchpad, discrete = 0) acumula até o passo.
        assert_eq!(s.wheel(0, -10.0), Decision::None);
        assert_eq!(
            s.wheel(0, -6.0),
            Decision::Triggered {
                path: vec![0],
                action: Some(Action::Media {
                    op: MediaOp::VolumeUp
                })
            }
        );
        // Ponteiro sobre item 2 (não é volume, baixo): roda não faz nada.
        s.cursor = Some((400.0, 500.0));
        assert_eq!(s.wheel(-1, 0.0), Decision::None);
        // Soltar o botão lateral depois de usar a roda fecha o menu sem escolher o item 2.
        assert_eq!(s.release(), Decision::Cancelled);
    }

    // Leva 3b, Task 12: seletor de janelas radial (OpenMode::HeldPushOut).
    #[test]
    fn held_push_out_opens_drawer_on_push_out_and_cancels_on_center_release() {
        let leaf = |label: &str, id: &str| MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::FocusWindow { id: id.into() }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        };
        let menu = Menu {
            items: vec![
                // Item 0 (topo): app com 2 janelas -> gaveta.
                MenuItem {
                    label: "Firefox".into(),
                    icon: Some("firefox".into()),
                    action: None,
                    items: vec![leaf("Docs", "{w1}"), leaf("Email", "{w2}")],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                },
                // Item 1 (direita): app com 1 janela -> folha.
                leaf("Konsole", "{w3}"),
                leaf("Dolphin", "{w4}"),
                leaf("Kate", "{w5}"),
            ],
        };

        // 1. Soltar no centro cancela (NÃO vira modo Click).
        let mut s = Session::new(menu.clone(), OpenMode::HeldPushOut);
        s.enter((500.0, 500.0));
        assert_eq!(s.release(), Decision::Cancelled);

        // 2. Soltar em cima de app com 1 janela (direita, item 1) seleciona a folha.
        let mut s = Session::new(menu.clone(), OpenMode::HeldPushOut);
        s.enter((500.0, 500.0));
        assert_eq!(s.motion((600.0, 500.0)), Decision::Changed);
        assert_eq!(s.release(), Decision::Selected(vec![1]));

        // 2b. Soltar DENTRO do anel sobre um app com várias janelas (topo, item 0) foca a
        // janela mais recente dele ([0, 0]) sem ficar em modo Click.
        let mut s = Session::new(menu.clone(), OpenMode::HeldPushOut);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((960.0, 540.0));
        assert_eq!(s.motion((960.0, 440.0)), Decision::Changed);
        assert!(s.path.is_empty());
        assert_eq!(s.release(), Decision::Selected(vec![0, 0]));

        // 3. App com várias janelas (topo, item 0): dentro do anel só destaca; empurrar além
        // de outer_radius abre a segunda roda mantendo o modo segurado, e soltar numa janela
        // escolhe [0, 1].
        let mut s = Session::new(menu.clone(), OpenMode::HeldPushOut);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((960.0, 540.0));
        // Dentro do anel (r = 100 < 180): só destaca, ainda na raiz.
        assert_eq!(s.motion((960.0, 440.0)), Decision::Changed);
        assert!(s.path.is_empty());
        // Empurra para fora (r = 190 > 180): abre a gaveta do Firefox, centrada no cursor,
        // mantendo HeldPushOut!
        assert_eq!(s.motion((960.0, 350.0)), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        assert_eq!(s.mode, OpenMode::HeldPushOut);
        assert_eq!(s.center, Some((960.0, 350.0)));
        // Na segunda roda (2 janelas: item 0 no topo, item 1 embaixo), move para baixo e solta.
        assert_eq!(s.motion((960.0, 450.0)), Decision::Changed);
        assert_eq!(s.release(), Decision::Selected(vec![0, 1]));

        // 4. Na segunda roda, soltar no centro cancela.
        let mut s = Session::new(menu.clone(), OpenMode::HeldPushOut);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((960.0, 540.0));
        assert_eq!(s.motion((960.0, 350.0)), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        assert_eq!(s.release(), Decision::Cancelled);

        // 5. Soltar antes do enter (pending_release) cancela ao entrar no centro.
        let mut s = Session::new(menu.clone(), OpenMode::HeldPushOut);
        assert_eq!(s.release(), Decision::None);
        assert_eq!(s.enter((500.0, 500.0)), Decision::Cancelled);

        // 6. Menu radial comum (OpenMode::HeldButton) NÃO abre gaveta ao empurrar para fora e
        // continua virando Click ao soltar no centro (D11 preservada).
        let mut normal = Session::new(menu, OpenMode::HeldButton);
        normal.bounds = Some((1920.0, 1080.0));
        normal.enter((960.0, 540.0));
        assert_eq!(normal.motion((960.0, 350.0)), Decision::Changed);
        assert!(normal.path.is_empty());
        assert_eq!(normal.motion((960.0, 540.0)), Decision::Changed);
        assert_eq!(normal.release(), Decision::Changed);
        assert_eq!(normal.mode, OpenMode::Click);
    }
}

#[cfg(test)]
mod thumbnail_session_tests {
    use super::*;
    use toolbox_core::window_switcher::{AppMeta, OpenWindow, build_thumbnail_menu};

    #[test]
    fn scroll_then_point_and_click_uses_the_global_index_on_the_second_page() {
        let windows: Vec<_> = (0..22)
            .map(|i| OpenWindow {
                id: i.to_string(),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: "Janela".into(),
                minimized: false,
                active: false,
            })
            .collect();
        let menu = build_thumbnail_menu(&windows, |_| AppMeta {
            name: "App".into(),
            icon: None,
        })
        .unwrap();
        let mut session = Session::new(menu, OpenMode::HeldThumbnails);
        session.bounds = Some((1920.0, 1080.0));
        session.enter((960.0, 540.0));
        assert_eq!(session.items().len(), 20);
        assert_eq!(session.wheel(1, 0.0), Decision::Changed);
        assert_eq!(session.items().len(), 2);
        assert_eq!(session.wheel(1, 0.0), Decision::None);
        let page2 = ThumbnailLayout::new(1920.0, 1080.0, 2);
        let (x, y) = page2.center(0);
        session.motion((f64::from(x), f64::from(y)));
        assert_eq!(session.click(0x110), Decision::Selected(vec![20]));

        session.motion((960.0, 540.0));
        assert_eq!(session.release(), Decision::Cancelled);
    }

    #[test]
    fn mru_release_selects_previous_until_the_pointer_moves() {
        let windows = [
            OpenWindow {
                id: "current".into(),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: String::new(),
                minimized: false,
                active: true,
            },
            OpenWindow {
                id: "previous".into(),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: String::new(),
                minimized: false,
                active: false,
            },
        ];
        let meta = |_: &OpenWindow| AppMeta {
            name: "App".into(),
            icon: None,
        };
        let build_apps = toolbox_core::window_switcher::build_window_menu;
        for bounds in [(1280.0, 720.0), (2560.0, 1440.0)] {
            for (menu, mode, target) in [
                (
                    build_apps(&windows, meta).unwrap(),
                    OpenMode::HeldPushOut,
                    vec![0, 1],
                ),
                (
                    build_thumbnail_menu(&windows, meta).unwrap(),
                    OpenMode::HeldThumbnails,
                    vec![1],
                ),
            ] {
                let make_session = || {
                    let mut session = Session::new(menu.clone(), mode);
                    session.mru_release_target = Some(target.clone());
                    session.bounds = Some(bounds);
                    session
                };

                // Soltou antes de chegar o enter; perto da borda o centro da roda é deslocado.
                let mut quick = make_session();
                assert_eq!(quick.release(), Decision::None);
                assert_eq!(quick.enter((3.0, 4.0)), Decision::Selected(target.clone()));

                // Clique direito fora de um cartão ou item não faz nada (sobre um, fecha a
                // janela: ver `pad_switcher_tests`).
                let mut right_click = make_session();
                right_click.enter((3.0, 4.0));
                assert_eq!(right_click.click(0x111), Decision::None);

                // O ponteiro sai do limiar da soltura rápida sem sair do centro da roda.
                let mut moved = make_session();
                let start = (bounds.0 / 2.0, bounds.1 / 2.0);
                moved.enter(start);
                moved.motion((start.0 + 24.0, start.1));
                moved.motion(start);
                assert_eq!(moved.release(), Decision::Cancelled);
            }
        }
    }

    #[test]
    fn opening_over_a_card_cancels_until_moved_and_then_has_no_dead_spot() {
        let windows: Vec<_> = (0..4)
            .map(|i| OpenWindow {
                id: format!("w{i}"),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: format!("Janela {i}"),
                minimized: false,
                active: false,
            })
            .collect();
        let menu = build_thumbnail_menu(&windows, |_| AppMeta {
            name: "App".into(),
            icon: None,
        })
        .unwrap();
        let layout = ThumbnailLayout::new(1920.0, 1080.0, 4);
        let (x, y) = layout.center(0);
        let start = (f64::from(x), f64::from(y));

        // Sem mover além do slop, soltar cancela mesmo abrindo em cima do cartão 0.
        let mut quick = Session::new(menu.clone(), OpenMode::HeldThumbnails);
        quick.bounds = Some((1920.0, 1080.0));
        quick.enter(start);
        assert_eq!(quick.selection(), Hit::Center);
        assert_eq!(quick.release(), Decision::Cancelled);

        // Depois que o usuário mexe o mouse, voltar ao ponto inicial do cartão 0
        // não pode abrir um buraco de 6 px que desmarca o cartão.
        let mut session = Session::new(menu, OpenMode::HeldThumbnails);
        session.bounds = Some((1920.0, 1080.0));
        session.enter(start);
        assert_eq!(session.motion((start.0 + 20.0, start.1)), Decision::Changed);
        assert_eq!(session.selection(), Hit::Item(0));
        session.motion(start);
        assert_eq!(session.selection(), Hit::Item(0));
        assert_eq!(session.release(), Decision::Selected(vec![0]));
    }

    #[test]
    fn thumbnail_motion_reuses_the_cached_layout() {
        let windows: Vec<_> = (0..6)
            .map(|i| OpenWindow {
                id: format!("w{i}"),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: format!("Janela {i}"),
                minimized: false,
                active: false,
            })
            .collect();
        let menu = build_thumbnail_menu(&windows, |_| AppMeta {
            name: "App".into(),
            icon: None,
        })
        .unwrap();
        let mut session = Session::new(menu, OpenMode::HeldThumbnails);
        session.bounds = Some((1920.0, 1080.0));
        session.enter((960.0, 540.0));
        for step in 0..300 {
            let x = 400.0 + f64::from(step) * 3.0;
            session.motion((x, 300.0 + f64::from(step % 50)));
            session.thumbnail_layout();
        }
        assert_eq!(session.thumbnail_layout_cache.computed(), 1);
        // Outra saída: refaz uma única vez.
        session.bounds = Some((2560.0, 1440.0));
        session.motion((1000.0, 700.0));
        session.thumbnail_layout();
        assert_eq!(session.thumbnail_layout_cache.computed(), 2);
    }

    #[test]
    fn thumbnail_leave_touchpad_scroll_right_click_and_pending_release() {
        let windows: Vec<_> = (0..22)
            .map(|i| OpenWindow {
                id: format!("w{i}"),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: format!("Janela {i}"),
                minimized: false,
                active: false,
            })
            .collect();
        let menu = build_thumbnail_menu(&windows, |_| AppMeta {
            name: "App".into(),
            icon: None,
        })
        .unwrap();

        // Soltar antes do enter cancela assim que o enter chega.
        let mut early = Session::new(menu.clone(), OpenMode::HeldThumbnails);
        early.bounds = Some((1920.0, 1080.0));
        assert_eq!(early.release(), Decision::None);
        assert_eq!(early.enter((960.0, 540.0)), Decision::Cancelled);

        let mut session = Session::new(menu, OpenMode::HeldThumbnails);
        session.bounds = Some((1920.0, 1080.0));
        session.enter((960.0, 540.0));
        // Rolagem contínua de touchpad acumula até passar de 15.0.
        assert_eq!(session.wheel(0, 8.0), Decision::None);
        assert_eq!(session.wheel(0, 8.0), Decision::Changed);
        assert_eq!(session.thumbnail_page, 1);
        // Rolar para cima volta à página 0 e para no limite.
        assert_eq!(session.wheel(-1, 0.0), Decision::Changed);
        assert_eq!(session.thumbnail_page, 0);
        assert_eq!(session.wheel(-1, 0.0), Decision::None);

        // Foco no cartão 0 + saída do ponteiro limpa o foco retido.
        let layout = ThumbnailLayout::new(1920.0, 1080.0, 20);
        let (x, y) = layout.center(0);
        assert_eq!(
            session.motion((f64::from(x), f64::from(y))),
            Decision::Changed
        );
        assert_eq!(session.thumbnail_focus, Some(0));
        assert_eq!(session.leave(), Decision::Changed);
        assert_eq!(session.thumbnail_focus, None);
        assert_eq!(session.selection(), Hit::Center);

        // Fora de um cartão o clique direito não faz nada; Esc sempre cancela.
        assert_eq!(session.click(0x111), Decision::None);
        assert_eq!(session.key_press(MenuKey::Escape), Decision::Cancelled);
        assert_eq!(
            keyboard_interactivity_for(true, true, false),
            KeyboardInteractivity::Exclusive
        );
    }
}

#[cfg(all(test, not(feature = "overlay-example")))]
#[path = "overlay_thumbnail_live.rs"]
mod thumbnail_live;

#[cfg(test)]
mod pad_switcher_tests {
    use super::*;
    use toolbox_core::window_switcher::{AppMeta, OpenWindow, build_thumbnail_menu};

    fn leaf(id: &str) -> MenuItem {
        MenuItem {
            label: id.into(),
            icon: None,
            action: Some(Action::FocusWindow { id: id.into() }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        }
    }

    /// Topo: app com 2 janelas (gaveta); direita, baixo, esquerda: apps de 1 janela.
    fn apps() -> Menu {
        let mut firefox = leaf("firefox");
        firefox.action = None;
        firefox.items = vec![leaf("w1"), leaf("w2")];
        Menu {
            items: vec![firefox, leaf("w3"), leaf("w4"), leaf("w5")],
        }
    }

    fn radial() -> Session {
        let mut s = Session::new(apps(), OpenMode::HeldPushOut);
        s.pad = true;
        s.screen_center = true;
        s.bounds = Some((1920.0, 1080.0));
        // O ponteiro entrou longe do centro: o seletor abre no centro da tela mesmo assim.
        s.enter((50.0, 50.0));
        s
    }

    #[test]
    fn the_switcher_opens_at_the_screen_center_whatever_the_pointer() {
        let s = radial();
        assert_eq!(s.center, Some((960.0, 540.0)));
    }

    #[test]
    fn right_stick_half_way_chooses_the_app_and_full_push_opens_its_windows() {
        let t = Instant::now();
        // Meio curso sobre o app de várias janelas (topo): a janela mais recente dele.
        let mut s = radial();
        s.pad_right(0.0, 0.0, t);
        s.pad_aim(0.0, -0.6, AimSource::Right);
        s.pad_right(0.0, -0.6, t);
        assert_eq!(
            s.pad_tick(t + PAD_STABLE_FOR),
            Decision::None,
            "ainda espera"
        );
        assert_eq!(
            s.pad_tick(t + PAD_PARTIAL_SETTLE),
            Decision::Selected(vec![0, 0])
        );
        // Curso todo: abre as janelas do app, sem escolher nenhuma.
        let mut s = radial();
        s.pad_right(0.0, 0.0, t);
        s.pad_aim(0.0, -1.0, AimSource::Right);
        s.pad_right(0.0, -1.0, t);
        assert_eq!(s.pad_tick(t + PAD_STABLE_FOR), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        // Dentro da gaveta, o direito escolhe a janela na hora.
        s.pad_right(0.0, 0.0, t);
        s.pad_aim(0.0, -0.6, AimSource::Right);
        s.pad_right(0.0, -0.6, t);
        assert_eq!(
            s.pad_tick(t + PAD_STABLE_FOR),
            Decision::Selected(vec![0, 0])
        );
    }

    #[test]
    fn right_stick_over_a_single_window_app_chooses_it_and_must_return_to_center_to_choose_again() {
        let t = Instant::now();
        let mut s = radial();
        s.pad_right(0.0, 0.0, t);
        s.pad_aim(0.8, 0.0, AimSource::Right);
        s.pad_right(0.8, 0.0, t);
        assert_eq!(
            s.pad_tick(t + PAD_PARTIAL_SETTLE),
            Decision::Selected(vec![1])
        );
        // Desarmado até voltar ao centro.
        let mut s = radial();
        s.pad_aim(0.8, 0.0, AimSource::Right);
        s.pad_right(0.8, 0.0, t);
        assert_eq!(s.pad_tick(t + PAD_PARTIAL_SETTLE), Decision::None);
    }

    #[test]
    fn left_stick_highlights_and_a_confirms_cancel_and_release_behave_like_the_menu() {
        let mut s = radial();
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(
            s.pad_release(false),
            Decision::None,
            "destaque: segue aberto"
        );
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![1]));
        // A sobre o app de várias janelas abre a gaveta; B sai do seletor sem escolher, mesmo
        // de dentro da gaveta.
        let mut s = radial();
        s.pad_aim(0.0, -0.8, AimSource::Dpad);
        assert_eq!(s.pad_confirm(), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        assert_eq!(s.pad_cancel(), Decision::Cancelled);
        assert_eq!(radial().pad_cancel(), Decision::Cancelled);
        assert_eq!(thumbs(3).pad_cancel(), Decision::Cancelled);
        // Soltar o botão sem nada destacado cancela.
        assert_eq!(radial().pad_release(false), Decision::Cancelled);
    }

    fn thumbs(count: usize) -> Session {
        let windows: Vec<_> = (0..count)
            .map(|i| OpenWindow {
                id: i.to_string(),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: "Janela".into(),
                minimized: false,
                active: false,
            })
            .collect();
        let menu = build_thumbnail_menu(&windows, |_| AppMeta {
            name: "App".into(),
            icon: None,
        })
        .unwrap();
        let mut s = Session::new(menu, OpenMode::HeldThumbnails);
        s.pad = true;
        s.screen_center = true;
        s.bounds = Some((1920.0, 1080.0));
        s.enter((50.0, 50.0));
        s
    }

    #[test]
    fn thumbnails_start_with_nothing_highlighted_and_release_cancels() {
        let s = thumbs(6);
        assert_eq!(s.selection(), Hit::Center);
        let mut s = thumbs(6);
        assert_eq!(s.pad_release(false), Decision::Cancelled);
    }

    #[test]
    fn left_stick_aims_at_the_card_in_its_direction_like_the_right_and_a_confirms() {
        let mut s = thumbs(6);
        // Do canto de cima à esquerda ao de cima à direita direto, sem passar pela grade.
        s.pad_aim(-0.9, -0.5, AimSource::Left);
        let top_left = s.thumbnail_focus.expect("destacou");
        assert_eq!(Some(top_left), s.thumb_by_direction(-0.9, -0.5));
        assert_eq!(s.pad_aim(0.9, -0.5, AimSource::Left), Decision::Changed);
        let top_right = s.thumbnail_focus.expect("destacou");
        assert_eq!(Some(top_right), s.thumb_by_direction(0.9, -0.5));
        assert_ne!(top_left, top_right);
        // Soltar o analógico mantém o destaque; só o A escolhe.
        assert_eq!(s.pad_aim(0.0, 0.0, AimSource::Left), Decision::None);
        assert_eq!(s.thumbnail_focus, Some(top_right));
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![top_right]));
    }

    #[test]
    fn dpad_walks_the_grid_one_card_per_push_and_a_confirms() {
        let mut s = thumbs(6);
        // Primeiro empurrão: o cartão mais perto do centro.
        assert_eq!(s.pad_aim(1.0, 0.0, AimSource::Dpad), Decision::Changed);
        let first = s.thumbnail_focus.expect("destacou");
        // Segurar não anda de novo; voltar ao centro e empurrar anda um cartão.
        assert_eq!(s.pad_aim(1.0, 0.0, AimSource::Dpad), Decision::None);
        s.pad_aim(0.0, 0.0, AimSource::Dpad);
        s.pad_aim(1.0, 0.0, AimSource::Dpad);
        let second = s.thumbnail_focus.expect("destacou");
        let layout = s.thumbnail_layout().expect("layout");
        assert!(
            layout.center(second).0 > layout.center(first).0,
            "{first} {second}"
        );
        // Para a esquerda volta.
        s.pad_aim(0.0, 0.0, AimSource::Dpad);
        s.pad_aim(-1.0, 0.0, AimSource::Dpad);
        assert_eq!(s.thumbnail_focus, Some(first));
        assert_eq!(s.selection(), Hit::Item(first));
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![first]));
    }

    #[test]
    fn the_pad_reaches_the_cards_of_the_next_pages_by_lb_rb_or_pushing_past_the_edge() {
        // 22 janelas: 20 na primeira página e 2 na segunda.
        let mut s = thumbs(22);
        assert_eq!(s.thumbnail_pages(), 2);
        // RB avança, com o primeiro cartão destacado; A escolhe a 21ª janela.
        assert_eq!(s.pad_shortcut(0x137), Decision::Changed);
        assert_eq!((s.thumbnail_page, s.thumbnail_focus), (1, Some(0)));
        assert_eq!(s.pad_shortcut(0x137), Decision::None, "última página");
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![20]));
        // LB volta.
        let mut s = thumbs(22);
        s.pad_shortcut(0x137);
        assert_eq!(s.pad_shortcut(0x136), Decision::Changed);
        assert_eq!(s.thumbnail_page, 0);
        assert_eq!(s.pad_shortcut(0x136), Decision::None, "primeira página");
        // Empurrar o D-pad para baixo além da última linha avança; para cima além da primeira
        // volta, no último cartão da página anterior.
        let mut s = thumbs(22);
        let push = |s: &mut Session, y: f32| {
            s.pad_aim(0.0, 0.0, AimSource::Dpad);
            s.pad_aim(0.0, y, AimSource::Dpad)
        };
        let mut guard = 0;
        while s.thumbnail_page == 0 && guard < 40 {
            push(&mut s, 1.0);
            guard += 1;
        }
        assert_eq!(
            s.thumbnail_page, 1,
            "chegou à segunda página em {guard} passos"
        );
        assert_eq!(s.thumbnail_focus, Some(0));
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![20]));
        // Para cima, ainda na linha de cima da página 2, volta à página 1.
        let mut guard = 0;
        while s.thumbnail_page == 1 && guard < 40 {
            push(&mut s, -1.0);
            guard += 1;
        }
        assert_eq!(s.thumbnail_page, 0);
        assert_eq!(
            s.thumbnail_focus,
            Some(19),
            "o último cartão da página anterior"
        );
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![19]));
    }

    #[test]
    fn right_stick_picks_the_card_in_that_direction_after_it_settles() {
        let t = Instant::now();
        let mut s = thumbs(6);
        s.pad_right(0.0, 0.0, t);
        s.pad_aim(-1.0, 0.0, AimSource::Right);
        s.pad_right(-1.0, 0.0, t);
        let picked = s.thumbnail_focus.expect("apontou");
        let layout = s.thumbnail_layout().expect("layout");
        assert!(
            layout.center(picked).0 < 960.0,
            "cartão à esquerda do centro"
        );
        assert_eq!(
            s.pad_tick(t + PAD_STABLE_FOR),
            Decision::Selected(vec![picked])
        );
    }

    fn thumb_menu(count: usize) -> Menu {
        let windows: Vec<_> = (0..count)
            .map(|i| OpenWindow {
                id: i.to_string(),
                app_id: "app".into(),
                desktop_file: String::new(),
                title: "Janela".into(),
                minimized: false,
                active: false,
            })
            .collect();
        build_thumbnail_menu(&windows, |_| AppMeta {
            name: "App".into(),
            icon: None,
        })
        .unwrap()
    }

    /// Miniaturas guiadas pelo mouse (botão lateral segurado), ponteiro no centro da tela.
    fn mouse_thumbs(count: usize) -> Session {
        let mut s = Session::new(thumb_menu(count), OpenMode::HeldThumbnails);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((960.0, 540.0));
        s
    }

    fn mouse_radial() -> Session {
        let mut s = Session::new(apps(), OpenMode::HeldPushOut);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((960.0, 540.0));
        s
    }

    #[test]
    fn right_click_over_a_card_asks_to_close_that_window_and_nothing_elsewhere() {
        let layout = ThumbnailLayout::new(1920.0, 1080.0, 4);
        let mut s = mouse_thumbs(4);
        s.mru_release_target = Some(vec![1]);
        // Fora de um cartão: nada (nem cancela).
        assert_eq!(s.click(0x111), Decision::None);
        let (x, y) = layout.center(2);
        s.motion((f64::from(x), f64::from(y)));
        assert_eq!(s.selection(), Hit::Item(2));
        assert_eq!(s.click(0x111), Decision::CloseWindow(vec![2]));
        // O seletor segue aberto e soltar depois não escolhe a "janela anterior" antiga.
        assert_eq!(s.mru_release_target, None);
        // O ponteiro saiu da tela: nenhum cartão em foco, nada a fechar.
        s.leave();
        assert_eq!(s.click(0x111), Decision::None);
        // Na segunda página, o caminho é o índice na lista inteira.
        let mut s = mouse_thumbs(22);
        s.pad_shortcut(0x137);
        let (x, y) = ThumbnailLayout::new(1920.0, 1080.0, 2).center(1);
        s.motion((f64::from(x), f64::from(y)));
        assert_eq!(s.click(0x111), Decision::CloseWindow(vec![21]));
    }

    #[test]
    fn right_click_in_the_radial_switcher_closes_only_a_window_item() {
        // Direita: app de uma janela (w3).
        let mut s = mouse_radial();
        s.motion((960.0 + 100.0, 540.0));
        assert_eq!(s.selection(), Hit::Item(1));
        assert_eq!(s.click(0x111), Decision::CloseWindow(vec![1]));
        // Topo: app com duas janelas (gaveta), não é uma janela.
        let mut s = mouse_radial();
        s.motion((960.0, 540.0 - 100.0));
        assert_eq!(s.selection(), Hit::Item(0));
        assert_eq!(s.click(0x111), Decision::None);
        // Centro: nada.
        let mut s = mouse_radial();
        assert_eq!(s.click(0x111), Decision::None);
        // Dentro da gaveta, a janela apontada.
        let mut s = mouse_radial();
        s.path = vec![0];
        s.motion((960.0 + 100.0, 540.0));
        let Hit::Item(i) = s.selection() else {
            panic!("item na gaveta")
        };
        assert_eq!(s.click(0x111), Decision::CloseWindow(vec![0, i]));
    }

    #[test]
    fn the_ordinary_menu_still_cancels_on_right_click() {
        let mut s = Session::new(apps(), OpenMode::HeldButton);
        s.bounds = Some((1920.0, 1080.0));
        s.enter((960.0, 540.0));
        s.motion((960.0 + 100.0, 540.0));
        assert_eq!(s.click(0x111), Decision::Cancelled);
    }

    #[test]
    fn x_closes_the_highlighted_window_and_nothing_without_one() {
        // Radial: o analógico esquerdo destaca; X fecha a janela destacada.
        let mut s = radial();
        assert_eq!(s.pad_shortcut(0x133), Decision::None, "nada destacado");
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.pad_shortcut(0x133), Decision::CloseWindow(vec![1]));
        // Sobre a gaveta de um app com várias janelas, X não fecha nada.
        let mut s = radial();
        s.pad_aim(0.0, -0.8, AimSource::Left);
        assert_eq!(s.pad_shortcut(0x133), Decision::None);
        // Y não faz nada no seletor.
        let mut s = radial();
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.pad_shortcut(0x134), Decision::None);
        // Miniaturas: X fecha o cartão em foco (índice global).
        let mut s = thumbs(6);
        assert_eq!(s.pad_shortcut(0x133), Decision::None, "nada destacado");
        s.pad_aim(1.0, 0.0, AimSource::Dpad);
        let focus = s.thumbnail_focus.expect("destacou");
        assert_eq!(s.pad_shortcut(0x133), Decision::CloseWindow(vec![focus]));
        let mut s = thumbs(22);
        s.pad_shortcut(0x137);
        assert_eq!(s.pad_shortcut(0x133), Decision::CloseWindow(vec![20]));
    }

    #[test]
    fn x_before_the_menu_has_a_center_waits_like_the_other_buttons() {
        let mut s = Session::new(thumb_menu(3), OpenMode::HeldThumbnails);
        s.pad = true;
        s.screen_center = true;
        s.bounds = Some((1920.0, 1080.0));
        s.pad_aim(1.0, 0.0, AimSource::Dpad);
        assert_eq!(s.pad_shortcut(0x133), Decision::None);
        let Decision::CloseWindow(path) = s.enter((50.0, 50.0)) else {
            panic!("X na fila fecha ao ganhar centro")
        };
        assert_eq!(path.len(), 1);
    }

    #[test]
    fn a_new_list_replaces_the_cards_and_keeps_the_switcher_open() {
        // Fechou o último cartão da segunda página: volta à primeira, foco no último que existe.
        let mut s = thumbs(21);
        s.pad_shortcut(0x137);
        assert_eq!((s.thumbnail_page, s.thumbnail_focus), (1, Some(0)));
        s.glyph_sizes.insert((vec![], 48));
        assert!(s.replace_menu(thumb_menu(20)));
        assert_eq!(s.menu.items.len(), 20);
        assert_eq!((s.thumbnail_page, s.thumbnail_focus), (0, Some(19)));
        assert!(s.glyph_sizes.is_empty(), "ícones do nível refeitos");
        assert_eq!(s.pad_confirm(), Decision::Selected(vec![19]));
        // Fechou um do meio: o foco fica no mesmo lugar (o próximo cartão).
        let mut s = thumbs(6);
        s.pad_aim(1.0, 0.0, AimSource::Dpad);
        let focus = s.thumbnail_focus.expect("destacou");
        s.mru_release_target = Some(vec![1]);
        assert!(s.replace_menu(thumb_menu(5)));
        assert_eq!(s.thumbnail_focus, Some(focus.min(4)));
        assert_eq!(s.mru_release_target, None);
        // Lista vazia não é aceita: quem chama fecha o seletor.
        assert!(!s.replace_menu(Menu { items: vec![] }));
        assert_eq!(s.menu.items.len(), 5);
    }

    #[test]
    fn a_new_list_without_the_open_drawer_returns_to_the_root() {
        let mut s = radial();
        s.pad_aim(0.0, -0.8, AimSource::Dpad);
        assert_eq!(s.pad_confirm(), Decision::Changed);
        assert_eq!(s.path, vec![0]);
        // Fechou uma das duas janelas do app: ele vira item de uma janela, sem gaveta.
        let menu = Menu {
            items: vec![leaf("w2"), leaf("w3"), leaf("w4"), leaf("w5")],
        };
        assert!(s.replace_menu(menu.clone()));
        assert!(s.path.is_empty());
        assert_eq!(s.menu, menu);
        // A gaveta que ainda existe continua aberta.
        let mut s = radial();
        s.path = vec![0];
        let mut firefox = leaf("firefox");
        firefox.action = None;
        firefox.items = vec![leaf("w1"), leaf("w2"), leaf("w9")];
        assert!(s.replace_menu(Menu {
            items: vec![firefox, leaf("w3")],
        }));
        assert_eq!(s.path, vec![0]);
    }

    fn drawer(name: &str, ids: &[&str]) -> MenuItem {
        let mut item = leaf(name);
        item.action = None;
        item.items = ids.iter().map(|id| leaf(id)).collect();
        item
    }

    #[test]
    fn a_new_list_keeps_the_open_drawer_by_its_windows_not_by_its_index() {
        // Firefox (w1, w2) no índice 0 e Konsole (k1, k2) no 1; a gaveta do Firefox aberta.
        let open = || {
            let mut s = radial();
            s.menu = Menu {
                items: vec![
                    drawer("firefox", &["w1", "w2"]),
                    drawer("konsole", &["k1", "k2"]),
                ],
            };
            s.path = vec![0];
            s
        };
        // Fechou a w1 e o Konsole passou à frente: a gaveta aberta continua a do Firefox, agora
        // no índice 1 (nunca a do Konsole, que ocupou o índice 0).
        let mut s = open();
        assert!(s.replace_menu(Menu {
            items: vec![
                drawer("konsole", &["k1", "k2"]),
                drawer("firefox", &["w2", "w9"])
            ],
        }));
        assert_eq!(s.path, vec![1]);
        // O Firefox virou um item de uma janela: volta à raiz, mesmo com outra gaveta no 0.
        let mut s = open();
        assert!(s.replace_menu(Menu {
            items: vec![drawer("konsole", &["k1", "k2"]), leaf("w2")],
        }));
        assert!(s.path.is_empty());
        // "Mais…" dentro da gaveta: a subgaveta também é achada pelas janelas dela.
        let mut s = radial();
        let mut firefox = drawer("firefox", &["w1"]);
        firefox.items.push(drawer("mais", &["w2", "w3"]));
        s.menu = Menu {
            items: vec![firefox, leaf("k1")],
        };
        s.path = vec![0, 1];
        let mut firefox = drawer("firefox", &["w1", "w4"]);
        firefox.items.push(drawer("mais", &["w3", "w5"]));
        assert!(s.replace_menu(Menu {
            items: vec![leaf("k1"), firefox],
        }));
        assert_eq!(s.path, vec![1, 2]);
    }

    #[test]
    fn closing_again_right_after_a_new_list_waits_a_moment() {
        let mut s = thumbs(6);
        s.pad_aim(1.0, 0.0, AimSource::Dpad);
        let focus = s.thumbnail_focus.expect("destacou");
        assert_eq!(s.pad_shortcut(0x133), Decision::CloseWindow(vec![focus]));
        assert!(s.replace_menu(thumb_menu(5)));
        // Toque duplo: logo depois da lista nova, o cartão em foco já é outra janela.
        assert_eq!(s.pad_shortcut(0x133), Decision::None);
        assert_eq!(s.click(0x111), Decision::None);
        // Passada a carência, fecha a janela em foco.
        s.close_blocked_until = Instant::now().checked_sub(Duration::from_millis(1));
        assert_eq!(
            s.pad_shortcut(0x133),
            Decision::CloseWindow(vec![focus.min(4)])
        );
        // A carência vale só depois de uma lista nova, não na abertura.
        let mut s = thumbs(3);
        assert_eq!(s.close_blocked_until, None);
        s.pad_aim(1.0, 0.0, AimSource::Dpad);
        assert!(matches!(s.pad_shortcut(0x133), Decision::CloseWindow(_)));
    }

    #[test]
    fn the_pad_close_button_follows_the_configuration() {
        // X é o botão do seletor: quem fecha é o Y; o X não fecha.
        let mut s = radial();
        s.pad_close = Some(0x134);
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.pad_shortcut(0x133), Decision::None);
        assert_eq!(s.pad_shortcut(0x134), Decision::CloseWindow(vec![1]));
        // Sem botão de fechar no controle: nenhum fecha; o botão direito do mouse, sim.
        let mut s = radial();
        s.pad_close = None;
        s.pad_aim(0.8, 0.0, AimSource::Left);
        assert_eq!(s.pad_shortcut(0x133), Decision::None);
        assert_eq!(s.pad_shortcut(0x134), Decision::None);
        assert_eq!(radial().pad_close, Some(0x133), "padrão: X");
    }

    #[test]
    fn a_new_list_is_refused_or_closes_the_switcher_when_it_cannot_be_shown() {
        let mut s = thumbs(3);
        s.generation = 7;
        let list = thumb_menu(2);
        assert_eq!(
            switcher_update(Some(&s), false, &list, 7),
            SwitcherUpdate::Replace
        );
        // Lista vazia ou inválida para a sessão viva: a sessão fecha (não fica na tela sem
        // dono, com o daemon já fechado).
        let empty = Menu { items: vec![] };
        assert_eq!(
            switcher_update(Some(&s), false, &empty, 7),
            SwitcherUpdate::Close
        );
        assert_eq!(
            switcher_update(Some(&s), false, &apps(), 7),
            SwitcherUpdate::Close,
            "gaveta não cabe nas miniaturas"
        );
        // Já fechando, de outra geração, outro menu ou nenhum: só a geração nova é cancelada.
        assert_eq!(
            switcher_update(Some(&s), true, &list, 7),
            SwitcherUpdate::Refuse
        );
        assert_eq!(
            switcher_update(Some(&s), false, &list, 6),
            SwitcherUpdate::Refuse
        );
        assert_eq!(
            switcher_update(None, false, &list, 7),
            SwitcherUpdate::Refuse
        );
        let mut ordinary = Session::new(apps(), OpenMode::HeldButton);
        ordinary.generation = 7;
        assert_eq!(
            switcher_update(Some(&ordinary), false, &apps(), 7),
            SwitcherUpdate::Refuse
        );
    }

    #[test]
    fn the_radial_switcher_always_has_the_close_hint() {
        // Não depende de `show_descriptions`: é a linha de ajuda do seletor radial.
        let s = radial();
        assert_eq!(
            switcher_hint(Some(&s), Some(0x133)).as_deref(),
            Some("Botão direito / X: fechar janela")
        );
        assert_eq!(
            switcher_hint(Some(&s), Some(0x134)).as_deref(),
            Some("Botão direito / Y: fechar janela")
        );
        assert_eq!(
            switcher_hint(Some(&s), None).as_deref(),
            Some("Botão direito: fechar janela")
        );
        // As miniaturas desenham a dica na linha delas; o menu comum não tem dica.
        assert_eq!(switcher_hint(Some(&thumbs(3)), Some(0x133)), None);
        let ordinary = Session::new(apps(), OpenMode::HeldButton);
        assert_eq!(switcher_hint(Some(&ordinary), Some(0x133)), None);
        assert_eq!(switcher_hint(None, Some(0x133)), None);
    }

    #[test]
    fn the_close_hint_sits_below_the_ring_clear_of_the_description() {
        let screen = Some((1920.0, 1080.0));
        let size = (300.0, 30.0);
        // Centrada embaixo do anel.
        assert_eq!(
            hint_origin((960.0, 400.0), size, None, screen),
            (810.0, 400.0 + HINT_ANCHOR)
        );
        // A descrição do item de baixo ocupa o lugar: a dica desce para depois dela.
        let description = (900.0, 588.0, 200.0, 80.0);
        assert_eq!(
            hint_origin((960.0, 400.0), size, Some(description), screen),
            (810.0, 588.0 + 80.0 + HINT_GAP)
        );
        // Uma descrição ao lado, fora da faixa da dica, não a empurra.
        let side = (1150.0, 380.0, 200.0, 40.0);
        assert_eq!(
            hint_origin((960.0, 400.0), size, Some(side), screen),
            (810.0, 400.0 + HINT_ANCHOR)
        );
        // Sem espaço embaixo: em cima do anel.
        assert_eq!(
            hint_origin((960.0, 950.0), size, None, screen),
            (810.0, 950.0 - HINT_ANCHOR - size.1)
        );
    }
}
