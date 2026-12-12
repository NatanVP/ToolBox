//! Regras do laço principal, puras: cada [`DaemonEvent`] vira uma lista de [`Effect`], que o
//! `main` executa na ordem. Nada aqui faz E/S, então tudo é testável sem mouse, compositor ou
//! Handy.
//!
//! Papéis simétricos: qualquer botão pode ser `RadialMenu`, `Action`, `Dictation` ou
//! `Disabled`. `Action` roda uma vez no `LongStart`, como um item escolhido no menu, e o
//! `LongEnd` não faz nada. A exceção é o atalho `keys` de trocar de janela (modificadores + Tab
//! ou crase, como `Alt+Tab` e `Meta+Tab`): os modificadores descem no `LongStart`, a roda toca a tecla de novo (para cima, com Shift) e
//! o `LongEnd` os solta, assim como o bloqueio, a suspensão, a queda da captura e o `Quit`.
//! O papel
//! (e o modo do ditado) em vigor no `LongStart` é o que o `LongEnd` fecha, mesmo que um reload
//! mude a configuração no meio do gesto.
//!
//! Perfis: a cada `ActiveWindow` e a cada reload, [`toolbox_core::resolve`] dá o menu, os papéis
//! e o bloqueio da janela ativa; só as diferenças viram efeitos. O menu aberto fica guardado: a
//! seleção vale para o menu que o usuário viu, mesmo que a janela ativa mude com ele aberto.
//!
//! Ditado com modo (D12): o modo vem do papel do botão em vigor no `LongStart` (cada perfil pode
//! trocar o modo do botão) ou do item do menu. O texto volta pelo hook do Handy, e
//! [`plan_hook`] decide o que fazer com ele: nada (sem sessão do ToolBox), devolver como veio
//! (modo normal) ou reescrever com o provedor do modo. Toda saída passa por
//! [`sanitize_output`]: sem controles nem sequências de escape e sem `\n` final. Em terminais
//! (`dictation.terminal_apps`, pelo `app_id` do KWin) as quebras de linha viram espaço: um Enter
//! colado executaria o comando. No modo `programacao`, editores com terminal embutido
//! ([`EMBEDDED_TERMINAL_APPS`], como o VS Code) contam como terminal: o `app_id` não diz se o
//! foco está no editor ou no terminal integrado, então vale o caso perigoso.
//!
//! Estado do ditado: há no máximo um em andamento (botão, ctl, bandeja ou menu). O item
//! "ditado" do menu começa um (como o `ctl dictate`) ou para o que está em andamento; o item
//! "cancelar" esquece qualquer um. A thread de trabalho devolve o resultado de cada
//! `StartDictation` (`DaemonEvent::DictationStart`): um início que não gravou (recusado durante
//! uma reescrita, falha do Handy) é esquecido, senão o próximo toggle viraria uma parada sem
//! efeito e os botões ficariam travados. Só o resultado do início mais recente conta: um
//! atrasado, de antes de uma parada e um novo início, não apaga o ditado novo.
//!
//! Concluir pelo mouse (modo alternância): enquanto há ditado começado pelo menu, pelo
//! `ctl dictate` ou pela bandeja (ninguém segura botão), [`State::click_capture`] fica `true` e o
//! `main` pede à captura que **retenha** o clique curto dos laterais
//! ([`toolbox_core::gesture::GestureMachine::set_click_capture`]). O clique retido chega como
//! [`DaemonEvent::CapturedClick`] e vira `StopDictation`: o Handy transcreve e cola, e a página
//! não volta. Escolhas:
//! - **Voltar e avançar** concluem do mesmo jeito: o avançar também não deve navegar no meio de
//!   um ditado, e um só gesto ("clique num lateral") é mais fácil de lembrar.
//! - **Longo** de qualquer lateral com gesto ligado, durante essa gravação, também conclui e não
//!   abre o menu nem começa outro ditado; o `LongEnd` dele não faz nada. Cancelar continua pela
//!   bandeja ou `toolboxd ctl dictate-cancel`.
//! - Ditado por segurar um botão (push-to-talk) não liga a retenção: nada muda nele.
//! - Clique retido sem ditado (corrida com o fim dele) vira [`Effect::ReplayClick`]: o clique
//!   original sai atrasado. Ele pode se perder (nunca ficar preso) se o mouse cair, se a captura
//!   reiniciar ou se o mesmo botão estiver repassado e pressionado quando o reenvio chegar.
//! - Estado preso: a retenção cai com a parada, o cancelamento, um início que não gravou, um erro
//!   da captura e o `Quit` (um erro do Handy não basta: pode ser de um ditado anterior, e o
//!   início que falha já chega como `DictationStart { recording: false }`); e a própria captura a desliga sozinha depois de
//!   [`toolbox_core::gesture::CLICK_CAPTURE_MAX_US`] (15 min), sem timer.

use toolbox_core::{
    Action, AimSource, ButtonRole, Config, CtlCommand, DaemonEvent, DictationMode, Effective, Menu,
    MenuItem, MenuOutcome, PadEvent, SideButton, Theme, WindowInfo, WindowSwitcher,
    action::{is_held_combo, is_window_switch_combo},
    clip_history::ClipboardConfig,
    dictation::DictationConfig,
    dictation::EMBEDDED_TERMINAL_APPS,
    resolve,
    rewrite::{AppKind, ModeSpec, Style, sanitize_output},
};

/// O que o `main` deve fazer. Sem `Eq`: o teste de tema leva um [`Theme`], que tem `f32`.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Suspender ou retomar a captura no dispositivo físico.
    SetSessionPaused(bool),
    /// `InputHandle::set_enabled`.
    SetEnabled(bool),
    /// `InputHandle::set_threshold_ms`.
    SetThreshold(u32),
    /// `InputHandle::set_wheel_hold`: o botão segura um atalho e a roda é dele.
    SetWheelHold(SideButton, bool),
    /// Teclado virtual: aguardar o foco, descer os modificadores e tocar a tecla do combo.
    HoldShortcut(String),
    /// Tocar de novo a tecla do atalho segurado; `reverse` = com Shift.
    TapShortcut { reverse: bool },
    /// Armar antes de abrir o seletor, que também pode confirmar por clique.
    BeginWindowSwitch,
    /// Encurtar a validade do pedido e subir os modificadores para confirmar o seletor.
    FinishWindowSwitch,
    /// Invalidar o pedido ao desabilitar a opção durante um gesto.
    CancelWindowSwitch,
    /// Subir os modificadores sem pedir mudança de monitor.
    ReleaseShortcut,
    /// `InputHandle::set_long_press` (`false` = papel `Disabled`).
    SetLongPress(SideButton, bool),
    /// Ler o `config.toml` de novo e chamar [`State::apply_config`].
    ReloadConfig,
    /// Encerrar (os efeitos de limpeza vêm antes, na mesma lista).
    Quit,
    /// `input.device` ou `handy.binary` mudou: só vale depois de reiniciar o daemon.
    RestartNeeded,
    /// `overlay.open(menu, …)`: `held = true` → `HeldButton`; `false` → `Click`. O menu já é o
    /// do perfil da janela ativa. `theme`: o tema do botão que abriu o menu (`buttons.*.theme`);
    /// `None` (sem tema no botão, ou aberto pelo ctl) é o tema geral. As gavetas com tema
    /// próprio vencem os dois (o overlay resolve a cada nível). `generation` identifica este
    /// menu e volta no desfecho ([`DaemonEvent::Menu`]); sem overlay, o `main` devolve na hora
    /// [`State::menu_unavailable`].
    OpenMenu {
        held: bool,
        menu: Menu,
        theme: Option<String>,
        generation: u64,
    },
    /// `overlay.pad_open(menu, …)`: o menu aberto pelo controle (analógico aponta, soltar ativa;
    /// sem teclado). `theme` e `generation` como em [`Effect::OpenMenu`].
    OpenPadMenu {
        menu: Menu,
        theme: Option<String>,
        generation: u64,
    },
    /// `overlay.pad_aim(x, y, source)`.
    PadAim { x: f32, y: f32, source: AimSource },
    /// `overlay.pad_right(x, y)`: o analógico direito sozinho.
    PadRight { x: f32, y: f32 },
    /// `overlay.pad_release(stay_open)`.
    PadRelease { stay_open: bool },
    /// `overlay.pad_confirm()`.
    PadConfirm,
    /// `overlay.pad_cancel()`.
    PadCancel,
    /// `overlay.pad_shortcut(code)`: botão de atalho do item.
    PadShortcut { code: u16 },
    /// O menu do controle acabou (ou nem abriu): a thread do controle volta ao início.
    PadMenuClosed,
    /// `overlay.release_held()`.
    ReleaseHeldMenu,
    /// `overlay.close()`.
    CloseMenu,
    /// Thread de trabalho: `handy.toggle(mode)` para começar o ditado do botão.
    StartDictation(DictationMode),
    /// Thread de trabalho: `handy.toggle(mode)` para parar; se falhar, `handy.cancel()`.
    StopDictation(DictationMode),
    /// Thread de trabalho: `handy.cancel()`.
    CancelDictation,
    /// Thread de trabalho: `actions::run` do item escolhido no menu.
    RunAction(Action),
    /// `InputHandle::replay_click`: o clique retido chegou sem ditado a concluir; reenviar o
    /// botão original.
    ReplayClick(SideButton),
    /// `ClipService::clear`: limpa o histórico de clipboard (memória e disco).
    ClearClipHistory,
    /// "Testar na tela": `overlay.set_theme(theme)` e `overlay.open(menu, Click)`. O `main`
    /// marca o prazo do teste ([`THEME_TEST`]) e, vencido, chama [`State::theme_test_expired`].
    /// `generation` como em [`Effect::OpenMenu`].
    OpenThemeTest {
        theme: Box<Theme>,
        /// Preferências globais em edição para este menu; `None`: as da configuração.
        preferences: Option<toolbox_core::config::MotionPreferences>,
        menu: Menu,
        generation: u64,
    },
    /// O teste acabou (o menu fechou): o `main` devolve ao overlay o tema em vigor.
    EndThemeTest,
    /// Leva 3b, Task 12: pede a lista de janelas ao KWin sob demanda e abre o seletor radial.
    OpenWindowSwitcher {
        switcher: WindowSwitcher,
        theme: Option<String>,
        generation: u64,
        /// Aberto pelo botão do Alt+Tab do controle: guiado por `PadAim` e companhia, no centro
        /// da tela.
        pad: bool,
    },
    /// Leva 3b, Task 12: foca a janela escolhida no seletor radial pela ponte do KWin.
    /// `bring_to_mouse`: leva a janela para o monitor sob o cursor (Task 10).
    FocusWindow { id: String, bring_to_mouse: bool },
    /// Fecha a janela `id` (pedido normal, pelo id interno do KWin) e manda ao seletor aberto na
    /// geração `generation`, no estilo `switcher`, a lista nova ([`State::renew_switcher`]).
    CloseWindow {
        id: String,
        generation: u64,
        switcher: WindowSwitcher,
    },
}

/// Quanto tempo o menu do "Testar na tela" fica aberto.
pub const THEME_TEST: std::time::Duration = std::time::Duration::from_secs(5);

/// O que a bandeja mostra. A pausa manual tem precedência sobre o bloqueio pela janela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indicator {
    Active,
    Paused,
    Blocked,
}

fn idx(b: SideButton) -> usize {
    match b {
        SideButton::Back => 0,
        SideButton::Forward => 1,
    }
}

const BUTTONS: [SideButton; 2] = [SideButton::Back, SideButton::Forward];

/// Gesto longo em andamento num botão.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Active {
    /// Abriu o menu em modo `HeldButton`.
    Menu,
    /// Começou o ditado neste modo.
    Dictation(DictationMode),
    /// Segura um atalho no teclado virtual; a roda o repete e o `LongEnd` o solta.
    /// `window_switch`: o atalho troca de janela (e não de aba).
    Held { window_switch: bool },
    /// Concluiu o ditado em modo alternância: o `LongEnd` não faz nada.
    Concluded,
}

/// Bloqueio e suspensão podem se sobrepor. Acordar não desbloqueia a sessão.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PauseReason {
    locked: bool,
    sleeping: bool,
}

#[derive(Debug, Default)]
enum SessionState {
    #[default]
    Active,
    Paused {
        reason: PauseReason,
    },
}

/// Estado do laço.
#[derive(Debug)]
pub struct State {
    config: Config,
    /// Pausa pedida pelo usuário (`ctl pause`/`toggle`).
    paused: bool,
    session: SessionState,
    /// Última janela ativa (padrão = nenhuma conhecida).
    window: WindowInfo,
    /// `resolve(config, window)`: menu, papéis e bloqueio em vigor.
    effective: Effective,
    /// Menu mostrado agora pelo overlay; a seleção é procurada nele.
    open_menu: Option<Menu>,
    /// Tema do botão que abriu o menu mostrado agora (`None`: o geral).
    open_theme: Option<String>,
    /// Tema das pílulas dos trabalhos começados pelo último gesto ([`State::pill_theme`]).
    pill_theme: Option<String>,
    /// O que cada botão começou no `LongStart` e o `LongEnd` deve fechar.
    active: [Option<Active>; 2],
    /// Ditado começado por `ctl dictate` (ou pela bandeja ou pelo menu), no modo que o
    /// `DictateStop` usa.
    ctl_dictation: Option<DictationMode>,
    /// `StartDictation` emitidos cujo resultado (`DaemonEvent::DictationStart`) ainda não veio.
    starts_pending: u32,
    /// Ditado escolhido no menu, no KRunner ou por `ctl`, à espera de [`State::take_chosen`]:
    /// vira `Start`/`StopDictation`, que a thread de trabalho não distingue do gesto.
    chosen: Option<Action>,
    /// O menu aberto é o do "Testar na tela": escolher um item não executa nada.
    theme_test: bool,
    /// Geração do último menu pedido ao overlay (gesto, ctl ou teste). Abrir um menu com outro
    /// aberto faz o overlay cancelar o antigo, e esse `Cancelled` chega depois da abertura nova:
    /// só o desfecho da geração atual mexe no estado.
    menu_generation: u64,
    /// Um seletor radial em abertura substituiu um menu já visível no overlay: se a lista do
    /// KWin falhar ou vier vazia, [`State::menu_unavailable`] fecha esse menu anterior.
    replaced_open_menu: bool,
    /// Geração do menu aberto pelo controle (gamepad), enquanto ele está aberto: o analógico, `A`
    /// e `B` só valem para ele, e o fim dele avisa a thread do controle ([`Effect::PadMenuClosed`]).
    pad_menu: Option<u64>,
    /// Geração e estilo do último seletor de janelas aberto: a lista nova depois de fechar uma
    /// janela é montada no mesmo estilo.
    open_switcher: Option<(u64, WindowSwitcher)>,
    /// Geração e lista do seletor antes da última lista nova ([`State::renew_switcher`]): uma
    /// escolha feita nela, em corrida com a troca, é achada pelo id da janela na lista nova.
    renewed_from: Option<(u64, Menu)>,
}

/// Caminho do item que foca a janela `id` em `menu` (na raiz ou numa gaveta).
fn window_path(menu: &Menu, id: &str) -> Option<Vec<usize>> {
    fn find(items: &[MenuItem], id: &str, path: &mut Vec<usize>) -> bool {
        for (index, item) in items.iter().enumerate() {
            path.push(index);
            let here = matches!(&item.action, Some(Action::FocusWindow { id: w }) if w == id);
            if here || find(&item.items, id, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = Vec::new();
    find(&menu.items, id, &mut path).then_some(path)
}

impl State {
    /// Estado inicial e os efeitos para aplicar a configuração na captura.
    pub fn new(config: Config) -> (State, Vec<Effect>) {
        let window = WindowInfo::default();
        let effective = resolve(&config, &window);
        let mut effects: Vec<Effect> = BUTTONS
            .iter()
            .map(|&b| Effect::SetLongPress(b, long_press(&effective, b)))
            .collect();
        effects.extend(
            BUTTONS
                .into_iter()
                .filter(|&b| wheel_hold(&effective, b))
                .map(|b| Effect::SetWheelHold(b, true)),
        );
        if !effective.gestures_enabled {
            effects.push(Effect::SetEnabled(false));
        }
        let st = State {
            config,
            paused: false,
            session: SessionState::Active,
            window,
            effective,
            open_menu: None,
            open_theme: None,
            pill_theme: None,
            active: [None, None],
            ctl_dictation: None,
            starts_pending: 0,
            chosen: None,
            theme_test: false,
            menu_generation: 0,
            replaced_open_menu: false,
            open_switcher: None,
            renewed_from: None,
            pad_menu: None,
        };
        (st, effects)
    }

    pub fn indicator(&self) -> Indicator {
        if self.paused || self.session_paused() {
            Indicator::Paused
        } else if self.effective.block.is_some() {
            Indicator::Blocked
        } else {
            Indicator::Active
        }
    }

    fn session_paused(&self) -> bool {
        matches!(self.session, SessionState::Paused { .. })
    }

    fn update_session(
        &mut self,
        event: &'static str,
        change: impl FnOnce(&mut PauseReason),
    ) -> Vec<Effect> {
        let before = match self.session {
            SessionState::Active => PauseReason::default(),
            SessionState::Paused { reason } => reason,
        };
        let mut reason = before;
        change(&mut reason);
        if reason == before {
            return Vec::new();
        }
        tracing::info!(evento = event, "sessão do sistema");
        let was_paused = self.session_paused();
        self.session = if reason.locked || reason.sleeping {
            SessionState::Paused { reason }
        } else {
            SessionState::Active
        };
        match (was_paused, self.session_paused()) {
            (false, true) => {
                let mut effects = vec![Effect::SetSessionPaused(true)];
                self.next_generation(); // Desfechos do menu antigo podem chegar após a retomada.
                effects.extend(self.abort_gestures(true));
                effects
            }
            (true, false) => vec![Effect::SetSessionPaused(false)],
            _ => Vec::new(),
        }
    }

    fn enabled(&self) -> bool {
        !self.paused && self.effective.gestures_enabled
    }

    /// Muda pausa/bloqueio e devolve `SetEnabled` só se o resultado mudou. Os dois motivos se
    /// combinam: um não apaga o outro.
    fn update_enabled(&mut self, f: impl FnOnce(&mut Self)) -> Vec<Effect> {
        let before = self.enabled();
        f(self);
        let after = self.enabled();
        if before == after {
            Vec::new()
        } else {
            vec![Effect::SetEnabled(after)]
        }
    }

    /// Recalcula o efetivo para a janela e a configuração atuais e devolve as diferenças:
    /// `SetLongPress` dos botões cujo papel ligou/desligou e `SetEnabled` se o bloqueio mudou.
    fn refresh(&mut self) -> Vec<Effect> {
        let new = resolve(&self.config, &self.window);
        if new.profile != self.effective.profile || new.block != self.effective.block {
            // Só o rótulo do perfil (escrito pelo usuário) e o motivo: nunca o título da janela.
            let perfil = new
                .profile
                .map(|i| self.config.profiles[i].label().to_owned());
            tracing::info!(perfil = ?perfil, bloqueio = ?new.block, "perfil efetivo");
        }
        let mut eff: Vec<Effect> = BUTTONS
            .into_iter()
            .filter(|&b| long_press(&new, b) != long_press(&self.effective, b))
            .map(|b| Effect::SetLongPress(b, long_press(&new, b)))
            .collect();
        eff.extend(
            BUTTONS
                .into_iter()
                .filter(|&b| wheel_hold(&new, b) != wheel_hold(&self.effective, b))
                .map(|b| Effect::SetWheelHold(b, wheel_hold(&new, b))),
        );
        eff.extend(self.update_enabled(|s| s.effective = new));
        eff
    }

    /// O menu que `button` abre: o `[menus.<nome>]` do papel dele ou, sem nome (e pelo ctl), o
    /// do perfil em vigor. `None`: menu nomeado ainda sem itens.
    fn menu_for(&self, button: Option<SideButton>) -> Option<Menu> {
        match button.map(|b| role(&self.effective, b)) {
            Some(ButtonRole::RadialMenu { menu: Some(name) }) => self
                .config
                .menus
                .get(name)
                .filter(|menu| !menu.items.is_empty())
                .cloned(),
            _ => Some(self.effective.menu.clone()),
        }
    }

    /// Abre o menu de [`State::menu_for`]; `button` é o botão que o abriu (`None`: o ctl).
    fn open_menu(&mut self, held: bool, button: Option<SideButton>) -> Vec<Effect> {
        let Some(menu) = self.menu_for(button) else {
            tracing::info!(botao = ?button, "menu do botão sem itens: nada a abrir");
            return Vec::new();
        };
        // Um gesto durante o teste de tema encerra o teste: o menu de verdade volta aos temas
        // em vigor e executa ações de novo.
        let mut eff = Vec::new();
        if std::mem::take(&mut self.theme_test) {
            eff.push(Effect::EndThemeTest);
        }
        let theme = self.button_theme(button);
        self.open_menu = Some(menu.clone());
        self.open_theme = theme.clone();
        eff.push(Effect::OpenMenu {
            held,
            menu,
            theme,
            generation: self.next_generation(),
        });
        eff
    }

    /// Nova geração de menu: as anteriores passam a ser de menus substituídos.
    fn next_generation(&mut self) -> u64 {
        self.menu_generation += 1;
        self.menu_generation
    }

    /// Registra o menu montado sob demanda (seletor radial de janelas) para a geração atual.
    /// Devolve `false` se outra geração já substituiu esta.
    pub fn set_open_menu(&mut self, generation: u64, menu: Menu) -> bool {
        if generation != self.menu_generation {
            return false;
        }
        self.replaced_open_menu = false;
        self.open_menu = Some(menu);
        true
    }

    /// A lista nova do seletor aberto na geração `generation`, depois de fechar uma janela, vira
    /// o menu aberto numa geração nova (devolvida, para o overlay passar a usá-la): uma escolha
    /// já feita na lista velha chega com a geração antiga e é descartada, em vez de achar outra
    /// janela no mesmo índice. `None` se esse seletor já fechou ou foi substituído.
    pub fn renew_switcher(&mut self, generation: u64, menu: Menu) -> Option<u64> {
        let (open, switcher) = self.open_switcher?;
        if open != generation || generation != self.menu_generation || self.open_menu.is_none() {
            return None;
        }
        let renewed = self.next_generation();
        self.open_switcher = Some((renewed, switcher));
        if self.pad_menu == Some(generation) {
            self.pad_menu = Some(renewed);
        }
        self.renewed_from = self.open_menu.replace(menu).map(|old| (generation, old));
        Some(renewed)
    }

    /// Escolha `path` feita na lista anterior do seletor aberto (o overlay soltou antes de a
    /// lista nova chegar): foca a mesma janela, achada pelo id na lista nova. Se ela foi a que
    /// fechou, nada; o `Cancelled` da geração nova, que o overlay manda em seguida, fecha o
    /// estado.
    fn old_list_choice(&mut self, path: &[usize]) -> Vec<Effect> {
        let old = self.renewed_from.take();
        let id = old
            .as_ref()
            .and_then(|(_, menu)| menu.item_at(path))
            .and_then(|item| match &item.action {
                Some(Action::FocusWindow { id }) => Some(id.as_str()),
                _ => None,
            });
        let found = id.and_then(|id| self.open_menu.as_ref().and_then(|m| window_path(m, id)));
        let Some(found) = found else {
            tracing::info!("escolha na lista anterior do seletor: a janela já fechou");
            return Vec::new();
        };
        tracing::info!("escolha na lista anterior do seletor, achada pela janela na lista nova");
        for a in &mut self.active {
            if *a == Some(Active::Menu) {
                *a = None;
            }
        }
        self.menu_selected(&found)
    }

    /// A escolha da geração `generation` veio da lista anterior do seletor aberto agora.
    fn is_old_switcher_list(&self, generation: u64) -> bool {
        self.renewed_from
            .as_ref()
            .is_some_and(|(g, _)| *g == generation)
            && self.open_menu.is_some()
            && self
                .open_switcher
                .is_some_and(|(g, _)| g == self.menu_generation)
    }

    /// Pedido do overlay para fechar a janela do item `path` do seletor `generation`.
    fn close_window(&self, generation: u64, path: &[usize]) -> Vec<Effect> {
        let Some((open, switcher)) = self.open_switcher.filter(|(g, _)| *g == generation) else {
            tracing::debug!(generation, "pedido de fechar fora do seletor de janelas");
            return Vec::new();
        };
        let item = self.open_menu.as_ref().and_then(|menu| menu.item_at(path));
        match item.and_then(|item| item.action.as_ref()) {
            Some(Action::FocusWindow { id }) => vec![Effect::CloseWindow {
                id: id.clone(),
                generation: open,
                switcher,
            }],
            _ => {
                tracing::warn!(?path, "pedido de fechar sem janela no caminho");
                Vec::new()
            }
        }
    }

    /// O menu `generation` não abriu (sem overlay, ou a thread dele terminou): nenhum
    /// desfecho virá, então o laço entrega o fechamento como se o overlay o tivesse cancelado.
    /// Se a abertura substituiria um menu Click já visível na tela, também emite `CloseMenu`.
    pub fn menu_unavailable(&mut self, generation: u64) -> Vec<Effect> {
        let need_close =
            generation == self.menu_generation && std::mem::take(&mut self.replaced_open_menu);
        let mut eff = self.handle(DaemonEvent::Menu {
            generation,
            outcome: MenuOutcome::Cancelled,
        });
        if need_close {
            eff.push(Effect::CloseMenu);
        }
        eff
    }

    /// Tema próprio do botão (`buttons.*.theme`), se houver; sem botão, nenhum.
    fn button_theme(&self, button: Option<SideButton>) -> Option<String> {
        button
            .and_then(|b| self.effective.buttons.theme_for(b))
            .map(str::to_owned)
    }

    /// Tema da pílula dos trabalhos que o último gesto começou: o da gaveta em que a ação foi
    /// escolhida (gaveta, depois botão, depois geral), o do botão que começou o ditado, ou
    /// `None` (o tema geral) para o que veio do ctl ou da bandeja. O `main` repassa ao overlay
    /// quando muda, antes de mandar o trabalho, e o overlay guarda o tema em cada pílula.
    pub fn pill_theme(&self) -> Option<&str> {
        self.pill_theme.as_deref()
    }

    /// "Testar na tela": abre o menu em vigor com `theme`. Com um menu já aberto (um gesto ou
    /// outro teste), o pedido é ignorado.
    fn theme_test(
        &mut self,
        theme: Box<Theme>,
        preferences: Option<toolbox_core::config::MotionPreferences>,
    ) -> Vec<Effect> {
        if self.open_menu.is_some() {
            tracing::info!("teste de tema ignorado: o menu já está aberto");
            return Vec::new();
        }
        self.theme_test = true;
        let menu = self.effective.menu.clone();
        self.open_menu = Some(menu.clone());
        self.open_theme = None;
        vec![Effect::OpenThemeTest {
            theme,
            preferences,
            menu,
            generation: self.next_generation(),
        }]
    }

    /// O prazo do teste venceu: fecha o menu. O fim do teste vem com o `Cancelled` do
    /// overlay, que sai no início da animação de fechar ([`State::end_theme_test`] se ele não
    /// vier); os temas em vigor que o fim reenvia o overlay só aplica quando essa animação
    /// termina.
    pub fn theme_test_expired(&self) -> Vec<Effect> {
        if self.theme_test {
            vec![Effect::CloseMenu]
        } else {
            Vec::new()
        }
    }

    /// Encerra o teste de tema, se houver um: o menu já fechou (ou o overlay não respondeu).
    pub fn end_theme_test(&mut self) -> Vec<Effect> {
        if std::mem::take(&mut self.theme_test) {
            self.open_menu = None;
            self.open_theme = None;
            vec![Effect::EndThemeTest]
        } else {
            Vec::new()
        }
    }

    /// Geração do último menu pedido ao overlay.
    pub fn menu_generation(&self) -> u64 {
        self.menu_generation
    }

    /// Há um menu aberto na tela (gesto, `ctl menu` ou teste de tema). O laço publica isto
    /// para a IPC recusar o "Testar na tela" com um erro, em vez de um `ok` que não abre nada.
    pub fn menu_open(&self) -> bool {
        self.open_menu.is_some()
    }

    /// Configuração em vigor (intensidade e loop do teste de tema).
    pub fn config(&self) -> &Config {
        &self.config
    }

    fn any_active(&self, what: impl Fn(&Active) -> bool) -> bool {
        self.active.iter().flatten().any(what)
    }

    /// Há ditado em andamento, por botão ou pelo ctl.
    fn dictating(&self) -> bool {
        self.ctl_dictation.is_some() || self.any_active(|a| matches!(a, Active::Dictation(_)))
    }

    /// Modo do ditado em andamento (ctl ou botão).
    fn dictation_mode(&self) -> Option<DictationMode> {
        self.ctl_dictation.or_else(|| {
            self.active.iter().flatten().find_map(|a| match a {
                Active::Dictation(m) => Some(*m),
                Active::Menu | Active::Held { .. } | Active::Concluded => None,
            })
        })
    }

    /// Esquece o ditado de qualquer origem; o `LongEnd` atrasado não faz nada.
    fn forget_dictation(&mut self) {
        self.ctl_dictation = None;
        for a in &mut self.active {
            if matches!(a, Some(Active::Dictation(_))) {
                *a = None;
            }
        }
    }

    fn start_dictation(&mut self, mode: DictationMode) -> Effect {
        self.starts_pending = self.starts_pending.saturating_add(1);
        Effect::StartDictation(mode)
    }

    /// Resultado de um `StartDictation`, na ordem. Um início que não gravou é esquecido, mas só
    /// se for o mais recente (nenhum outro pendente).
    fn dictation_started(&mut self, recording: bool) -> Vec<Effect> {
        self.starts_pending = self.starts_pending.saturating_sub(1);
        if !recording && self.starts_pending == 0 && self.dictating() {
            tracing::info!("ditado não começou; estado esquecido");
            self.forget_dictation();
        }
        Vec::new()
    }

    /// `ctl dictate [modo]`: o mesmo `StartDictation` do gesto. Recusa se já há ditado (o
    /// toggle o pararia) ou se o modo não existe na configuração.
    fn ctl_dictate(&mut self, mode: Option<DictationMode>) -> Vec<Effect> {
        let mode = mode.unwrap_or(self.config.dictation.default_mode);
        if self.dictating() {
            tracing::info!(
                modo = mode.id(),
                "ctl dictate ignorado: já há ditado em andamento"
            );
            return Vec::new();
        }
        if self.config.dictation.mode(mode).is_none() {
            tracing::warn!(modo = mode.id(), "ctl dictate: modo de ditado não existe");
            return Vec::new();
        }
        self.ctl_dictation = Some(mode);
        vec![self.start_dictation(mode)]
    }

    /// `ctl dictate-stop`: para o ditado do ctl com o modo que o começou.
    /// [`State::ctl_dictate`] pedido pelo `ctl`: se começou, vale para o "Repetir".
    fn ctl_dictate_chosen(&mut self, mode: Option<DictationMode>) -> Vec<Effect> {
        let effects = self.ctl_dictate(mode);
        if !effects.is_empty() {
            self.chosen = self.ctl_dictation.map(|mode| Action::Dictation { mode });
        }
        effects
    }

    fn ctl_dictate_stop(&mut self) -> Vec<Effect> {
        match self.ctl_dictation.take() {
            Some(mode) => vec![Effect::StopDictation(mode)],
            None => Vec::new(),
        }
    }

    /// Os laterais devem reter o clique curto: há ditado em modo alternância (menu, ctl ou
    /// bandeja) em andamento. O `main` repassa as mudanças à captura.
    pub fn click_capture(&self) -> bool {
        self.ctl_dictation.is_some()
    }

    /// Clique curto retido: conclui o ditado em modo alternância; sem ele (acabou entre o
    /// clique e aqui), devolve o clique ao app.
    fn captured_click(&mut self, b: SideButton) -> Vec<Effect> {
        if self.ctl_dictation.is_some() {
            tracing::info!(botao = ?b, "clique curto concluiu o ditado");
            self.ctl_dictate_stop()
        } else {
            vec![Effect::ReplayClick(b)]
        }
    }

    /// Esquece os gestos em andamento e devolve a limpeza: fechar o menu e cancelar o ditado
    /// em andamento (de botão ou em modo alternância), se houver. A pausa do sistema também
    /// descarta sessões já paradas cujo hook ainda pode tentar colar.
    fn abort_gestures(&mut self, discard_pending_dictation: bool) -> Vec<Effect> {
        let mut eff = vec![Effect::CloseMenu];
        if self.dictating() || discard_pending_dictation {
            eff.push(Effect::CancelDictation);
        }
        if self.any_active(|a| matches!(a, Active::Held { .. })) {
            eff.push(Effect::ReleaseShortcut);
        }
        self.ctl_dictation = None;
        self.active = [None, None];
        self.open_menu = None;
        self.open_theme = None;
        self.replaced_open_menu = false;
        if self.pad_menu.take().is_some() {
            eff.push(Effect::PadMenuClosed);
        }
        if std::mem::take(&mut self.theme_test) {
            eff.push(Effect::EndThemeTest);
        }
        eff
    }

    /// Gesto do controle ([`PadEvent`]). `Open` abre o menu global pelo caminho do controle; o
    /// resto só vale com o menu do controle aberto. Um menu já aberto (mouse, ctl ou teste) não
    /// é tocado: o controle espera.
    fn pad(&mut self, event: PadEvent) -> Vec<Effect> {
        match event {
            PadEvent::Open => {
                if !self.enabled()
                    || self.session_paused()
                    || self.open_menu.is_some()
                    || self.any_active(|a| *a == Active::Menu)
                    || self.theme_test
                {
                    return vec![Effect::PadMenuClosed];
                }
                let mut eff = self.open_menu(true, None);
                let mut opened = false;
                for e in &mut eff {
                    if let Effect::OpenMenu {
                        menu,
                        theme,
                        generation,
                        ..
                    } = e
                    {
                        self.pad_menu = Some(*generation);
                        opened = true;
                        *e = Effect::OpenPadMenu {
                            menu: std::mem::take(menu),
                            theme: theme.take(),
                            generation: *generation,
                        };
                    }
                }
                if !opened {
                    eff.push(Effect::PadMenuClosed);
                }
                eff
            }
            PadEvent::SwitcherOpen => {
                if !self.enabled()
                    || self.session_paused()
                    || self.open_menu.is_some()
                    || self.any_active(|a| *a == Active::Menu)
                    || self.theme_test
                {
                    return vec![Effect::PadMenuClosed];
                }
                let generation = self.next_generation();
                self.pad_menu = Some(generation);
                self.open_theme = None;
                let switcher = self.pad_switcher_style();
                self.open_switcher = Some((generation, switcher));
                // O menu do seletor só existe depois da lista do KWin (`set_open_menu`).
                vec![Effect::OpenWindowSwitcher {
                    switcher,
                    theme: None,
                    generation,
                    pad: true,
                }]
            }
            // Atalho direto do modo mouse: sem gaveta nem botão, o tema geral (e não o do
            // gesto anterior).
            PadEvent::MouseAction(action) => {
                self.pill_theme = None;
                self.run_chosen(&action)
            }
            _ if self.pad_menu.is_none() => Vec::new(),
            // A origem da direção (esquerdo, direito, D-pad) já foi resolvida pelo gesto.
            PadEvent::Aim { x, y, source } => vec![Effect::PadAim { x, y, source }],
            PadEvent::Right { x, y } => vec![Effect::PadRight { x, y }],
            PadEvent::Release => vec![Effect::PadRelease {
                stay_open: self.config.gamepad.stay_open,
            }],
            PadEvent::Confirm => vec![Effect::PadConfirm],
            PadEvent::Cancel => vec![Effect::PadCancel],
            PadEvent::Shortcut { code } => vec![Effect::PadShortcut { code }],
            // Fecha à força: o fim (outcome `Cancelled`) libera a thread do controle.
            PadEvent::Abort => vec![Effect::CloseMenu],
        }
    }

    /// Estilo do seletor aberto pelo controle: o do Alt+Tab radial do mouse (Forward, depois
    /// Back); sem nenhum botão do mouse usando o radial, o Radial.
    fn pad_switcher_style(&self) -> WindowSwitcher {
        [SideButton::Forward, SideButton::Back]
            .into_iter()
            .map(|b| self.effective.buttons.window_switcher_for(b))
            .find(|s| s.is_radial())
            .unwrap_or(WindowSwitcher::Radial)
    }

    fn long_start(&mut self, b: SideButton) -> Vec<Effect> {
        // Com um atalho segurado, o outro botão não faz nada: o que ele disparasse sairia
        // misturado com os modificadores.
        if self.any_active(|a| matches!(a, Active::Held { .. })) {
            return Vec::new();
        }
        // Ditado em modo alternância gravando: o longo também conclui, sem abrir o menu.
        if self.ctl_dictation.is_some() && role(&self.effective, b) != &ButtonRole::Disabled {
            tracing::info!(botao = ?b, "pressionamento longo concluiu o ditado");
            self.active[idx(b)] = Some(Active::Concluded);
            return self.ctl_dictate_stop();
        }
        // Um gesto por vez de cada tipo: um segundo botão não reabre o menu nem alterna o
        // ditado que o primeiro começou (isso o pararia).
        let (active, eff) = match role(&self.effective, b) {
            ButtonRole::RadialMenu { .. } if !self.any_active(|a| *a == Active::Menu) => {
                let eff = self.open_menu(true, Some(b));
                // Nada aberto (menu sem itens): não há o que o `LongEnd` soltar.
                ((!eff.is_empty()).then_some(Active::Menu), eff)
            }
            ButtonRole::Action { action } => {
                let action = action.clone();
                self.pill_theme = self.button_theme(Some(b));
                if let Some(combo) = held_combo(&action) {
                    let switcher = self.effective.buttons.window_switcher_for(b);
                    if is_window_switch_combo(combo) && switcher.is_radial() {
                        if self.any_active(|a| *a == Active::Menu) {
                            return Vec::new();
                        }
                        let mut eff = Vec::new();
                        if std::mem::take(&mut self.theme_test) {
                            eff.push(Effect::EndThemeTest);
                        }
                        let theme = self.button_theme(Some(b));
                        self.replaced_open_menu = self.open_menu.is_some();
                        self.open_menu = None;
                        self.open_theme = theme.clone();
                        let generation = self.next_generation();
                        self.open_switcher = Some((generation, switcher));
                        self.active[idx(b)] = Some(Active::Menu);
                        eff.push(Effect::OpenWindowSwitcher {
                            switcher,
                            theme,
                            generation,
                            pad: false,
                        });
                        return eff;
                    }
                    let combo = combo.to_owned();
                    let window_switch =
                        self.config.input.window_to_mouse_monitor && is_window_switch_combo(&combo);
                    self.chosen = Some(action); // lembrado para o "Repetir"
                    self.active[idx(b)] = Some(Active::Held { window_switch });
                    let hold = Effect::HoldShortcut(combo);
                    return if window_switch {
                        vec![Effect::BeginWindowSwitch, hold]
                    } else {
                        vec![hold]
                    };
                }
                // Ditado vira alternância, como no menu: conta para o "Repetir" em `chosen`.
                (None, self.run_chosen(&action))
            }
            ButtonRole::Dictation { mode } if !self.dictating() => {
                // Sem modo no botão: o `dictation.default_mode` em vigor agora.
                let mode = mode.unwrap_or(self.config.dictation.default_mode);
                self.pill_theme = self.button_theme(Some(b));
                (
                    Some(Active::Dictation(mode)),
                    vec![self.start_dictation(mode)],
                )
            }
            _ => (None, Vec::new()),
        };
        self.active[idx(b)] = active;
        eff
    }

    fn long_end(&mut self, b: SideButton) -> Vec<Effect> {
        match self.active[idx(b)].take() {
            Some(Active::Menu) => vec![Effect::ReleaseHeldMenu],
            Some(Active::Held {
                window_switch: true,
            }) if self.config.input.window_to_mouse_monitor => {
                vec![Effect::FinishWindowSwitch]
            }
            Some(Active::Held { .. }) => vec![Effect::ReleaseShortcut],
            Some(Active::Dictation(mode)) => vec![Effect::StopDictation(mode)],
            Some(Active::Concluded) | None => Vec::new(),
        }
    }

    fn menu_selected(&mut self, path: &[usize]) -> Vec<Effect> {
        let menu = self
            .open_menu
            .take()
            .unwrap_or_else(|| self.effective.menu.clone());
        let button_theme = self.open_theme.take();
        // A gaveta em que o item estava: o caminho sem o último índice.
        let drawer = &path[..path.len().saturating_sub(1)];
        self.pill_theme = Some(
            menu.item_at(path)
                .and_then(|item| item.theme.as_deref())
                .unwrap_or_else(|| {
                    toolbox_core::menu::effective_theme(
                        &menu,
                        drawer,
                        button_theme.as_deref(),
                        &self.config.theme,
                    )
                })
                .to_owned(),
        );
        match menu.item_at(path).and_then(|i| i.action.as_ref()) {
            Some(Action::FocusWindow { id }) => vec![Effect::FocusWindow {
                id: id.clone(),
                bring_to_mouse: self.config.input.window_to_mouse_monitor,
            }],
            Some(a) => self.run_chosen(a),
            None => {
                tracing::warn!(?path, "item do menu sem ação (submenu ou caminho inválido)");
                Vec::new()
            }
        }
    }

    /// Item acionado sem fechar o menu (ex.: volume repetido por clique, tecla ou roda).
    /// Mantém `open_menu`, `open_theme` e `active` intactos para permitir novas repetições.
    fn menu_triggered(&mut self, path: &[usize], override_action: Option<Action>) -> Vec<Effect> {
        let menu = self.open_menu.as_ref().unwrap_or(&self.effective.menu);
        let drawer = &path[..path.len().saturating_sub(1)];
        let pill_theme = menu
            .item_at(path)
            .and_then(|item| item.theme.as_deref())
            .unwrap_or_else(|| {
                toolbox_core::menu::effective_theme(
                    menu,
                    drawer,
                    self.open_theme.as_deref(),
                    &self.config.theme,
                )
            })
            .to_owned();
        let action = override_action.or_else(|| menu.item_at(path).and_then(|i| i.action.clone()));
        self.pill_theme = Some(pill_theme);
        match action {
            Some(a) => self.run_chosen(&a),
            None => {
                tracing::warn!(
                    ?path,
                    "item acionado sem ação (submenu ou caminho inválido)"
                );
                Vec::new()
            }
        }
    }

    /// O ditado escolhido desde a última chamada.
    pub fn take_chosen(&mut self) -> Option<Action> {
        self.chosen.take()
    }

    /// A ação escolhida, no menu radial ou na busca do KRunner.
    fn run_chosen(&mut self, action: &Action) -> Vec<Effect> {
        match action {
            // Ditado: o toggle do Handy pararia o que está em andamento ou começaria um; o laço
            // acompanha, para a bandeja e o ctl não pensarem o contrário.
            &Action::Dictation { mode } => {
                self.chosen = Some(Action::Dictation { mode });
                match self.dictation_mode() {
                    Some(current) => {
                        self.forget_dictation();
                        vec![Effect::StopDictation(current)]
                    }
                    None => self.ctl_dictate(Some(mode)),
                }
            }
            Action::DictationCancel => {
                self.forget_dictation();
                vec![Effect::RunAction(Action::DictationCancel)]
            }
            a => vec![Effect::RunAction(a.clone())],
        }
    }

    pub fn handle(&mut self, ev: DaemonEvent) -> Vec<Effect> {
        // O fim do menu do controle (escolha ou cancelamento, mesmo de um menu já substituído)
        // libera a thread do controle.
        let pad_closed = matches!(
            &ev,
            DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Selected(_) | MenuOutcome::Cancelled,
            } if Some(*generation) == self.pad_menu
        );
        let mut eff = self.handle_event(ev);
        if pad_closed {
            self.pad_menu = None;
            eff.push(Effect::PadMenuClosed);
        } else if self.pad_menu.is_some_and(|g| g != self.menu_generation) {
            // Outro menu (mouse, seletor, KRunner) substituiu o do controle: o controle não
            // guia o menu dos outros.
            self.pad_menu = None;
            eff.push(Effect::PadMenuClosed);
        }
        eff
    }

    fn handle_event(&mut self, ev: DaemonEvent) -> Vec<Effect> {
        match ev {
            DaemonEvent::Pad(event) => self.pad(event),
            DaemonEvent::SessionLocked => self.update_session("bloqueio", |r| r.locked = true),
            DaemonEvent::SessionUnlocked => {
                self.update_session("desbloqueio", |r| r.locked = false)
            }
            DaemonEvent::Sleeping => self.update_session("suspensão", |r| r.sleeping = true),
            DaemonEvent::Woke => self.update_session("retomada", |r| r.sleeping = false),
            DaemonEvent::LongStart(_) if !self.enabled() => Vec::new(),
            DaemonEvent::LongStart(_)
            | DaemonEvent::LongEnd(_)
            | DaemonEvent::Wheel { .. }
            | DaemonEvent::CapturedClick(_)
            | DaemonEvent::Menu { .. }
            | DaemonEvent::ThemeTest(..)
            | DaemonEvent::RunAction(_)
            | DaemonEvent::RunMenuAction { .. }
            | DaemonEvent::Ctl(
                CtlCommand::OpenMenu
                | CtlCommand::Dictate(_)
                | CtlCommand::DictateToggle
                | CtlCommand::DictateStop
                | CtlCommand::ClipHistory
                | CtlCommand::Repeat,
            ) if self.session_paused() => Vec::new(),
            // Roda para cima (`steps > 0`) volta na lista: Shift+tecla.
            DaemonEvent::Wheel { button, steps }
                if matches!(self.active[idx(button)], Some(Active::Held { .. })) =>
            {
                let tap = Effect::TapShortcut { reverse: steps > 0 };
                vec![tap; steps.unsigned_abs() as usize]
            }
            DaemonEvent::Wheel { .. } => Vec::new(),
            DaemonEvent::LongStart(b) => self.long_start(b),
            DaemonEvent::LongEnd(b) => self.long_end(b),
            DaemonEvent::CapturedClick(b) => self.captured_click(b),
            // Desfecho de um menu já substituído por outro (o overlay cancela o aberto ao
            // abrir o novo): o estado é do menu novo, nada muda. Decisão: uma escolha feita no
            // menu velho, em corrida com a abertura do novo, é descartada, porque executá-la
            // agiria sob um menu que o usuário já não vê; fica registrada no log.
            DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Selected(path),
            } if generation != self.menu_generation && self.is_old_switcher_list(generation) => {
                self.old_list_choice(&path)
            }
            DaemonEvent::Menu {
                generation,
                outcome,
            } if generation != self.menu_generation => {
                if matches!(
                    outcome,
                    MenuOutcome::Selected(_)
                        | MenuOutcome::Triggered { .. }
                        | MenuOutcome::CloseWindow(_)
                ) {
                    tracing::info!(
                        generation,
                        atual = self.menu_generation,
                        "escolha num menu substituído descartada: o menu novo vence"
                    );
                } else {
                    tracing::debug!(
                        generation,
                        atual = self.menu_generation,
                        "desfecho de menu substituído"
                    );
                }
                Vec::new()
            }
            // No "Testar na tela", um disparo sem fechar (volume) não executa nada nem encerra
            // o teste; fechar (escolhido ou cancelado) encerra o teste sem executar ação.
            DaemonEvent::Menu {
                outcome: MenuOutcome::Triggered { .. } | MenuOutcome::CloseWindow(_),
                ..
            } if self.theme_test => Vec::new(),
            DaemonEvent::Menu { .. } if self.theme_test => self.end_theme_test(),
            DaemonEvent::ThemeTest(theme, preferences) => self.theme_test(theme, preferences),
            DaemonEvent::RunAction(action) => {
                self.pill_theme = None;
                self.run_chosen(&action)
            }
            DaemonEvent::RunMenuAction { action, theme } => {
                self.pill_theme = Some(theme);
                self.run_chosen(&action)
            }
            DaemonEvent::Menu {
                outcome: MenuOutcome::Triggered { path, action },
                ..
            } => self.menu_triggered(&path, action),
            // O seletor continua aberto: o botão segurado e o controle seguem com ele.
            DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::CloseWindow(path),
            } => self.close_window(generation, &path),
            DaemonEvent::Menu {
                outcome: MenuOutcome::Selected(path),
                ..
            } => {
                // O menu fechou: um `LongEnd` atrasado do botão que o segurava não faz nada.
                for a in &mut self.active {
                    if *a == Some(Active::Menu) {
                        *a = None;
                    }
                }
                self.menu_selected(&path)
            }
            DaemonEvent::Menu {
                outcome: MenuOutcome::Cancelled,
                ..
            } => {
                for a in &mut self.active {
                    if *a == Some(Active::Menu) {
                        *a = None;
                    }
                }
                self.open_menu = None;
                self.open_theme = None;
                self.renewed_from = None;
                Vec::new()
            }
            DaemonEvent::ActiveWindow(w) => {
                self.window = w;
                self.refresh()
            }
            DaemonEvent::DictationStart { recording } => self.dictation_started(recording),
            DaemonEvent::Ctl(c) => match c {
                CtlCommand::Pause => self.update_enabled(|s| s.paused = true),
                CtlCommand::Resume => self.update_enabled(|s| s.paused = false),
                CtlCommand::Toggle => self.update_enabled(|s| s.paused = !s.paused),
                CtlCommand::OpenMenu => self.open_menu(false, None),
                CtlCommand::ReloadConfig => vec![Effect::ReloadConfig],
                CtlCommand::Quit => {
                    // Ordem: fechar o menu, cancelar o ditado; o `main` solta o grab e
                    // descarrega o KWin depois do `Quit`.
                    let mut eff = self.abort_gestures(false);
                    eff.push(Effect::Quit);
                    eff
                }
                CtlCommand::Dictate(mode) => {
                    self.pill_theme = None;
                    self.ctl_dictate_chosen(mode)
                }
                CtlCommand::DictateStop => self.ctl_dictate_stop(),
                CtlCommand::DictateToggle if self.ctl_dictation.is_some() => {
                    self.ctl_dictate_stop()
                }
                CtlCommand::DictateToggle => {
                    self.pill_theme = None;
                    self.ctl_dictate_chosen(None)
                }
                CtlCommand::ClipClear => vec![Effect::ClearClipHistory],
                // O mesmo caminho do item do menu; vale também com os gestos pausados.
                CtlCommand::ClipHistory => {
                    self.pill_theme = None;
                    vec![Effect::RunAction(Action::ClipboardHistory)]
                }
                // Como o item "Repetir" do menu; vale também com os gestos pausados.
                CtlCommand::Repeat => {
                    self.pill_theme = None;
                    vec![Effect::RunAction(Action::Repeat)]
                }
                // A IPC troca o pedido pelo `DaemonEvent::ThemeTest`, com o tema já validado;
                // sozinho, sem tema, não há o que abrir.
                CtlCommand::TestTheme => Vec::new(),
                CtlCommand::DictateCancel => {
                    self.forget_dictation();
                    // O mesmo caminho do item "cancelar" do menu: `handy --cancel` e a
                    // reescrita em andamento abortada pelo laço.
                    vec![Effect::RunAction(Action::DictationCancel)]
                }
            },
            // A captura morreu: nenhum `LongEnd` virá para o que estava em andamento.
            DaemonEvent::IntegrationError {
                source: "input", ..
            } => self.abort_gestures(false),
            // Outras integrações: o `main` registra; o laço segue.
            DaemonEvent::IntegrationError { .. } => Vec::new(),
        }
    }

    /// `[dictation]` em vigor (o serviço do hook acompanha os reloads).
    pub fn dictation(&self) -> &DictationConfig {
        &self.config.dictation
    }

    /// `[clipboard]` em vigor (o serviço do histórico acompanha os reloads).
    pub fn clipboard(&self) -> &ClipboardConfig {
        &self.config.clipboard
    }

    /// Troca a configuração (reload) e devolve só o que mudou.
    pub fn apply_config(&mut self, new: Config) -> Vec<Effect> {
        let mut eff = Vec::new();
        if new.input.long_press_ms != self.config.input.long_press_ms {
            eff.push(Effect::SetThreshold(new.input.long_press_ms));
        }
        if self.config.input.window_to_mouse_monitor && !new.input.window_to_mouse_monitor {
            eff.push(Effect::CancelWindowSwitch);
        }
        if new.input.device != self.config.input.device || new.handy != self.config.handy {
            eff.push(Effect::RestartNeeded);
        }
        self.config = new;
        // Perfis, papéis e regras de bloqueio podem ter mudado para a janela atual.
        eff.extend(self.refresh());
        eff
    }
}

/// O que fazer com o texto que chegou pelo hook do Handy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookPlan {
    /// Sem sessão do ToolBox (atalho do próprio Handy): o texto volta só sem controles
    /// (ver [`local_output`]).
    Untouched { app: AppKind },
    /// Sessão sem reescrita (normal, `post_process` ou um modo que sumiu num reload).
    Local { mode: String, app: AppKind },
    /// Reescrever com `provider` (nome em `[dictation.providers.*]`).
    Rewrite {
        spec: ModeSpec,
        provider: String,
        app: AppKind,
    },
}

/// Tipo do app de destino pelo `app_id` da janela ativa (nunca pelo título).
pub fn app_kind(config: &DictationConfig, app_id: &str) -> AppKind {
    if !app_id.is_empty()
        && config
            .terminal_apps
            .iter()
            .any(|t| t.eq_ignore_ascii_case(app_id))
    {
        AppKind::Terminal
    } else {
        AppKind::Other
    }
}

/// Decide o destino do texto da sessão `session` (a que a fila associou ao pedido do hook).
pub fn plan_hook(
    config: &DictationConfig,
    session: Option<DictationMode>,
    app_id: &str,
) -> HookPlan {
    let app = app_kind(config, app_id);
    let Some(mode) = session else {
        return HookPlan::Untouched { app };
    };
    let spec = config.mode(mode);
    let app = match &spec {
        Some(spec) if spec.style == Style::Programacao && is_embedded_terminal(app_id) => {
            AppKind::Terminal
        }
        _ => app,
    };
    match spec {
        Some(spec) if spec.needs_rewrite() => match spec.provider.clone() {
            Some(provider) => HookPlan::Rewrite {
                spec,
                provider,
                app,
            },
            None => HookPlan::Local { mode: spec.id, app },
        },
        Some(spec) => HookPlan::Local { mode: spec.id, app },
        None => HookPlan::Local {
            mode: mode.id().to_owned(),
            app,
        },
    }
}

/// Editor com terminal integrado (VS Code e derivados), pelo `app_id`.
fn is_embedded_terminal(app_id: &str) -> bool {
    EMBEDDED_TERMINAL_APPS
        .iter()
        .any(|t| t.eq_ignore_ascii_case(app_id))
}

/// Texto sem reescrita (modo normal, sem sessão ou queda para o original) ajustado ao
/// destino por [`sanitize_output`]: sem controles nem `\n` final; num terminal, quebras de
/// linha viram espaço.
pub fn local_output(text: &str, app: AppKind) -> String {
    sanitize_output(text, app)
}

fn role(e: &Effective, b: SideButton) -> &ButtonRole {
    match b {
        SideButton::Back => &e.buttons.back,
        SideButton::Forward => &e.buttons.forward,
    }
}

/// O botão tem gesto longo (`false` = papel `Disabled`: o clique longo passa direto).
fn long_press(e: &Effective, b: SideButton) -> bool {
    role(e, b) != &ButtonRole::Disabled
}

/// O combo, se a ação é um atalho que o botão segura (troca de janela).
fn held_combo(action: &Action) -> Option<&str> {
    match action {
        Action::Keys { combo } if is_held_combo(combo) => Some(combo),
        _ => None,
    }
}

/// O botão segura um atalho no teclado virtual: a roda é dele durante o gesto longo.
/// No seletor radial de janelas (`is_window_switch_combo` + `WindowSwitcher::Radial`), a roda
/// não é segurada; `Ctrl+Tab` (troca de aba) continua segurando normalmente.
fn wheel_hold(e: &Effective, b: SideButton) -> bool {
    let Some(combo) = (match role(e, b) {
        ButtonRole::Action { action } => held_combo(action),
        _ => None,
    }) else {
        return false;
    };
    !(is_window_switch_combo(combo) && e.buttons.window_switcher_for(b).is_radial())
}

#[cfg(test)]
mod tests {
    use super::*;
    use DictationMode::{Plain, PostProcess};

    /// Modo padrão (`corrigido`, com IA): o do botão e do `ctl` sem modo explícito.
    fn def() -> DictationMode {
        toolbox_core::dictation::default_dictation_mode()
    }
    use SideButton::{Back, Forward};
    use toolbox_core::{Menu, MenuItem};

    fn window(app: &str, fullscreen: bool) -> DaemonEvent {
        DaemonEvent::ActiveWindow(WindowInfo {
            app_id: app.into(),
            fullscreen,
            ..WindowInfo::default()
        })
    }

    /// `OpenMenu` com o menu global padrão, na geração atual de `s` (a do menu que acabou de
    /// abrir).
    fn opened(s: &State, held: bool) -> Effect {
        Effect::OpenMenu {
            held,
            menu: Config::default().menu,
            theme: None,
            generation: s.menu_generation,
        }
    }

    /// Desfecho do menu aberto agora (a geração atual), como o overlay o entrega.
    fn outcome(s: &State, outcome: MenuOutcome) -> DaemonEvent {
        DaemonEvent::Menu {
            generation: s.menu_generation,
            outcome,
        }
    }

    fn ctl(c: CtlCommand) -> DaemonEvent {
        DaemonEvent::Ctl(c)
    }

    fn input_died() -> DaemonEvent {
        DaemonEvent::IntegrationError {
            source: "input",
            message: "x".into(),
        }
    }

    fn with_roles(back: ButtonRole, forward: ButtonRole) -> State {
        let mut c = Config::default();
        c.buttons.back = back;
        c.buttons.forward = forward;
        State::new(c).0
    }

    fn keys(combo: &str) -> Action {
        Action::Keys {
            combo: combo.into(),
        }
    }

    fn front_menu_config(items: Vec<MenuItem>) -> Config {
        let mut c = Config::default();
        c.menus.insert("frente".into(), Menu { items });
        c.buttons.forward = ButtonRole::RadialMenu {
            menu: Some("frente".into()),
        };
        c
    }

    fn front_item() -> MenuItem {
        let mut item = Config::default().menu.items[1].items[0].clone();
        item.action = Some(keys("alt+F4"));
        item
    }

    #[test]
    fn forward_radial_menu_opens_and_selects_in_the_named_menu() {
        let c = front_menu_config(vec![front_item()]);
        let menu = c.menus["frente"].clone();
        let mut s = State::new(c).0;
        let eff = s.handle(DaemonEvent::LongStart(Forward));
        assert!(
            matches!(eff.as_slice(), [Effect::OpenMenu { menu: m, held: true, .. }] if *m == menu),
            "{eff:?}"
        );
        assert_eq!(
            s.handle(outcome(&s, MenuOutcome::Selected(vec![0]))),
            vec![Effect::RunAction(keys("alt+F4"))]
        );
        // O outro botão continua no menu principal.
        s.handle(DaemonEvent::LongStart(Back));
        assert_eq!(s.open_menu, Some(Config::default().menu));
    }

    #[test]
    fn empty_named_menu_opens_nothing_and_does_not_get_stuck() {
        let mut s = State::new(front_menu_config(Vec::new())).0;
        assert_eq!(s.handle(DaemonEvent::LongStart(Forward)), Vec::new());
        assert!(!s.menu_open());
        assert_eq!(s.handle(DaemonEvent::LongEnd(Forward)), Vec::new());
    }

    #[test]
    fn long_press_with_action_role_runs_it_once() {
        let action = keys("f5");
        let mut s = with_roles(
            ButtonRole::Disabled,
            ButtonRole::Action {
                action: action.clone(),
            },
        );
        for _ in 0..2 {
            assert_eq!(
                s.handle(DaemonEvent::LongStart(Forward)),
                vec![Effect::RunAction(action.clone())]
            );
            assert_eq!(s.handle(DaemonEvent::LongEnd(Forward)), Vec::new());
        }
    }

    fn shortcut(combo: &str) -> ButtonRole {
        ButtonRole::Action {
            action: keys(combo),
        }
    }

    #[test]
    fn alt_tab_role_holds_alt_until_release() {
        let mut s = with_roles(ButtonRole::Disabled, shortcut("Alt+Tab"));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::HoldShortcut("Alt+Tab".into())]
        );
        assert_eq!(s.take_chosen(), Some(keys("Alt+Tab")), "vale no Repetir");
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseShortcut]
        );
        assert_eq!(s.handle(DaemonEvent::LongEnd(Forward)), Vec::new());
    }

    #[test]
    fn held_switcher_arms_before_opening_and_finishes_on_release() {
        let mut c = Config::default();
        c.input.window_to_mouse_monitor = true;
        c.buttons.forward = shortcut("Alt+Tab");
        let (mut s, _) = State::new(c);
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![
                Effect::BeginWindowSwitch,
                Effect::HoldShortcut("Alt+Tab".into())
            ]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::FinishWindowSwitch]
        );
    }

    #[test]
    fn tab_switching_combos_never_ask_for_a_window() {
        for combo in ["Ctrl+Tab", "Ctrl+Shift+Tab", "Ctrl+grave"] {
            let mut c = Config::default();
            c.input.window_to_mouse_monitor = true;
            c.buttons.forward = shortcut(combo);
            let (mut s, _) = State::new(c);
            assert_eq!(
                s.handle(DaemonEvent::LongStart(Forward)),
                vec![Effect::HoldShortcut(combo.into())],
                "{combo}"
            );
            assert_eq!(
                s.handle(DaemonEvent::LongEnd(Forward)),
                vec![Effect::ReleaseShortcut],
                "{combo}"
            );
        }
    }

    #[test]
    fn interrupted_switcher_never_moves_a_window() {
        for ev in [
            DaemonEvent::SessionLocked,
            DaemonEvent::Sleeping,
            ctl(CtlCommand::Quit),
            input_died(),
        ] {
            let mut c = Config::default();
            c.input.window_to_mouse_monitor = true;
            c.buttons.forward = shortcut("Alt+Tab");
            let (mut s, _) = State::new(c);
            s.handle(DaemonEvent::LongStart(Forward));
            let effects = s.handle(ev);
            assert!(effects.contains(&Effect::ReleaseShortcut));
            assert!(!effects.contains(&Effect::FinishWindowSwitch));
        }
    }

    #[test]
    fn meta_tab_also_held() {
        let (_, setup) = State::new({
            let mut c = Config::default();
            c.buttons.back = shortcut("Meta+Tab");
            c
        });
        assert!(setup.contains(&Effect::SetWheelHold(Back, true)));
        assert!(!setup.contains(&Effect::SetWheelHold(Forward, true)));
        let mut s = with_roles(shortcut("Meta+Tab"), ButtonRole::Disabled);
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![Effect::HoldShortcut("Meta+Tab".into())]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::ReleaseShortcut]
        );
    }

    #[test]
    fn wheel_while_held_taps_tab_and_shift_tab() {
        let wheel = |steps| DaemonEvent::Wheel {
            button: Forward,
            steps,
        };
        let mut s = with_roles(ButtonRole::Disabled, shortcut("Alt+Tab"));
        assert_eq!(s.handle(wheel(-1)), Vec::new(), "sem segurar, nada");
        s.handle(DaemonEvent::LongStart(Forward));
        assert_eq!(
            s.handle(wheel(-1)),
            vec![Effect::TapShortcut { reverse: false }]
        );
        assert_eq!(
            s.handle(wheel(2)),
            vec![Effect::TapShortcut { reverse: true }; 2]
        );
        s.handle(DaemonEvent::LongEnd(Forward));
        assert_eq!(s.handle(wheel(-1)), Vec::new());
    }

    #[test]
    fn ctrl_v_is_a_single_tap() {
        for combo in ["Ctrl+V", "Ctrl+Shift+T"] {
            let mut c = Config::default();
            c.buttons.forward = shortcut(combo);
            let (mut s, setup) = State::new(c);
            assert!(!setup.contains(&Effect::SetWheelHold(Forward, true)));
            assert_eq!(
                s.handle(DaemonEvent::LongStart(Forward)),
                vec![Effect::RunAction(keys(combo))]
            );
            assert_eq!(s.handle(DaemonEvent::LongEnd(Forward)), Vec::new());
        }
    }

    #[test]
    fn combo_without_modifier_is_a_single_tap() {
        let mut c = Config::default();
        c.buttons.forward = shortcut("f5");
        let (mut s, setup) = State::new(c);
        assert!(!setup.contains(&Effect::SetWheelHold(Forward, true)));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::RunAction(keys("f5"))]
        );
        assert_eq!(s.handle(DaemonEvent::LongEnd(Forward)), Vec::new());
    }

    #[test]
    fn held_shortcut_is_released_on_lock_sleep_quit_and_capture_failure() {
        for ev in [
            DaemonEvent::SessionLocked,
            DaemonEvent::Sleeping,
            ctl(CtlCommand::Quit),
            // Watchdog, panic na captura e mouse desconectado chegam assim.
            input_died(),
        ] {
            let mut s = with_roles(ButtonRole::Disabled, shortcut("Alt+Tab"));
            s.handle(DaemonEvent::LongStart(Forward));
            let effects = s.handle(ev.clone());
            assert!(effects.contains(&Effect::ReleaseShortcut), "{ev:?}");
            assert_eq!(s.handle(DaemonEvent::LongEnd(Forward)), Vec::new());
        }
    }

    #[test]
    fn other_button_does_nothing_while_a_shortcut_is_held() {
        let mut s = with_roles(ButtonRole::RadialMenu { menu: None }, shortcut("Alt+Tab"));
        s.handle(DaemonEvent::LongStart(Forward));
        assert_eq!(s.handle(DaemonEvent::LongStart(Back)), Vec::new());
        assert_eq!(s.handle(DaemonEvent::LongEnd(Back)), Vec::new());
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseShortcut]
        );
    }

    #[test]
    fn reload_mid_hold_still_releases_and_updates_the_wheel() {
        let mut s = with_roles(ButtonRole::Disabled, shortcut("Alt+Tab"));
        s.handle(DaemonEvent::LongStart(Forward));
        let mut c = Config::default();
        c.buttons.back = ButtonRole::Disabled;
        c.buttons.forward = shortcut("f5");
        assert!(
            s.apply_config(c)
                .contains(&Effect::SetWheelHold(Forward, false))
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseShortcut]
        );
    }

    /// Máquina de gestos da captura ligada ao laço: o caminho do botão físico até a ação.
    #[test]
    fn long_press_with_keys_role_never_holds_the_mouse() {
        use toolbox_core::gesture::{GestureInput as In, GestureMachine, GestureOutput as Out};
        let action = keys("f5");
        let mut c = Config::default();
        c.buttons.forward = ButtonRole::Action {
            action: action.clone(),
        };
        let (mut s, setup) = State::new(c);
        assert!(setup.contains(&Effect::SetLongPress(Forward, true)));

        let mut machine = GestureMachine::new(250);
        let mut out = Vec::new();
        machine.step(In::Press(Forward, 0), &mut out);
        machine.step(In::Tick(250_000), &mut out);
        machine.step(In::Tick(900_000), &mut out);
        machine.step(In::Release(Forward, 1_000_000), &mut out);
        let mut effects = Vec::new();
        for o in &out {
            match *o {
                Out::LongStart { button, .. } => {
                    effects.extend(s.handle(DaemonEvent::LongStart(button)))
                }
                Out::LongEnd { button, .. } => {
                    effects.extend(s.handle(DaemonEvent::LongEnd(button)))
                }
                other => panic!("o botão original não pode sair no longo: {other:?}"),
            }
        }
        assert_eq!(effects, vec![Effect::RunAction(action)]);
        // Nada pendente: sem retenção de clique, sem menu, sem prazo na máquina.
        assert!(!s.click_capture());
        assert!(!s.menu_open());
        assert_eq!(machine.next_deadline(), None);
        // O clique curto seguinte continua sendo o original.
        out.clear();
        machine.step(In::Press(Forward, 2_000_000), &mut out);
        machine.step(In::Release(Forward, 2_100_000), &mut out);
        assert!(
            matches!(
                out.as_slice(),
                [Out::Click {
                    button: Forward,
                    ..
                }]
            ),
            "{out:?}"
        );
    }

    #[test]
    fn button_action_with_dictation_is_a_toggle_remembered_for_repeat() {
        let action = Action::Dictation { mode: Plain };
        let mut s = with_roles(
            ButtonRole::Disabled,
            ButtonRole::Action {
                action: action.clone(),
            },
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(Plain)]
        );
        assert_eq!(s.take_chosen(), Some(action));
        assert_eq!(s.handle(DaemonEvent::LongEnd(Forward)), Vec::new());
        assert!(s.click_capture());
    }

    fn theme_under_test() -> Box<Theme> {
        let mut theme = Theme::toolbox();
        theme.title = "Em teste".into();
        Box::new(theme)
    }

    #[test]
    fn ctl_repetir_vira_a_acao_repeat_mesmo_pausado() {
        let mut s = State::new(Config::default()).0;
        s.handle(ctl(CtlCommand::Pause));
        assert_eq!(
            s.handle(ctl(CtlCommand::Repeat)),
            vec![Effect::RunAction(Action::Repeat)]
        );
    }

    #[test]
    fn theme_test_opens_the_menu_and_never_runs_actions() {
        let mut s = State::new(Config::default()).0;
        let theme = theme_under_test();
        assert_eq!(
            s.handle(DaemonEvent::ThemeTest(theme.clone(), None)),
            vec![Effect::OpenThemeTest {
                theme,
                preferences: None,
                menu: Config::default().menu,
                generation: 1,
            }]
        );
        // Escolher um item só encerra o teste.
        assert_eq!(
            s.handle(outcome(&s, MenuOutcome::Selected(vec![0]))),
            vec![Effect::EndThemeTest]
        );
        // Depois do teste, o menu volta a executar.
        s.handle(ctl(CtlCommand::OpenMenu));
        let after = s.handle(outcome(&s, MenuOutcome::Selected(vec![0])));
        assert!(!after.contains(&Effect::EndThemeTest), "{after:?}");
    }

    #[test]
    fn theme_test_passes_the_edited_preferences_to_the_loop() {
        let mut s = State::new(Config::default()).0;
        let prefs = Config {
            motion_speed: 0.75,
            ..Config::default()
        }
        .motion_preferences();
        let effects = s.handle(DaemonEvent::ThemeTest(theme_under_test(), Some(prefs)));
        assert!(
            matches!(&effects[..], [Effect::OpenThemeTest { preferences: Some(p), .. }] if *p == prefs),
            "{effects:?}"
        );
        // A configuração em vigor não muda: as preferências valem só para o teste.
        assert_eq!(s.config().motion_speed, Config::default().motion_speed);
    }

    #[test]
    fn theme_test_expires_closes_and_ends_on_cancel() {
        let mut s = State::new(Config::default()).0;
        assert!(
            s.theme_test_expired().is_empty(),
            "sem teste, nada a fechar"
        );
        assert!(s.end_theme_test().is_empty());
        s.handle(DaemonEvent::ThemeTest(theme_under_test(), None));
        assert_eq!(s.theme_test_expired(), vec![Effect::CloseMenu]);
        assert_eq!(
            s.handle(outcome(&s, MenuOutcome::Cancelled)),
            vec![Effect::EndThemeTest]
        );
        // Sem `Cancelled` (overlay travado), o laço encerra à força, uma vez só.
        s.handle(DaemonEvent::ThemeTest(theme_under_test(), None));
        assert_eq!(s.end_theme_test(), vec![Effect::EndThemeTest]);
        assert!(s.end_theme_test().is_empty());
        // O comando cru nunca abre nada: a IPC é que traz o tema.
        assert!(s.handle(ctl(CtlCommand::TestTheme)).is_empty());
    }

    #[test]
    fn theme_test_waits_for_open_menu_and_yields_to_gestures() {
        let mut s = State::new(Config::default()).0;
        assert!(!s.menu_open());
        s.handle(ctl(CtlCommand::OpenMenu));
        // O que o laço publica para a IPC responder "já há um menu aberto".
        assert!(s.menu_open());
        assert!(
            s.handle(DaemonEvent::ThemeTest(theme_under_test(), None))
                .is_empty(),
            "com o menu aberto, o teste é ignorado"
        );
        s.handle(outcome(&s, MenuOutcome::Cancelled));
        assert!(!s.menu_open());
        s.handle(DaemonEvent::ThemeTest(theme_under_test(), None));
        assert!(s.menu_open(), "o menu do teste também conta");
        // Um gesto durante o teste encerra o teste e abre o menu de verdade.
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![Effect::EndThemeTest, opened(&s, true)]
        );
        // Sair também encerra o teste (o tema volta antes do fim).
        s.handle(outcome(&s, MenuOutcome::Cancelled));
        s.handle(DaemonEvent::ThemeTest(theme_under_test(), None));
        let quit = s.handle(ctl(CtlCommand::Quit));
        assert!(quit.contains(&Effect::EndThemeTest), "{quit:?}");
    }

    #[test]
    fn gesto_com_tema_no_botao_encerra_o_teste_e_abre_no_tema_do_botao() {
        let mut c = Config::default();
        c.buttons.theme.back = Some("memphis".into());
        let mut s = State::new(c).0;
        s.handle(DaemonEvent::ThemeTest(theme_under_test(), None));
        let test = s.menu_generation;
        // O teste abre sem tema de botão: o tema em teste é o geral do menu inteiro.
        assert!(s.open_theme.is_none());
        assert!(matches!(
            s.handle(DaemonEvent::LongStart(Back)).as_slice(),
            [Effect::EndThemeTest, Effect::OpenMenu { held: true, theme: Some(t), .. }]
                if t == "memphis"
        ));
        // O overlay, ao abrir o menu do gesto, cancela o do teste: esse `Cancelled` chega
        // depois e não apaga nada do menu novo.
        let late = s.handle(DaemonEvent::Menu {
            generation: test,
            outcome: MenuOutcome::Cancelled,
        });
        assert!(late.is_empty(), "{late:?}");
        assert!(s.menu_open());
        // Soltar o botão ainda escolhe no menu segurado.
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::ReleaseHeldMenu]
        );
        // O menu de verdade executa de novo (Apps → Terminal), e a pílula leva o tema do
        // botão.
        let eff = s.handle(outcome(&s, MenuOutcome::Selected(vec![2, 0])));
        assert!(!eff.contains(&Effect::EndThemeTest), "{eff:?}");
        assert!(
            matches!(eff.as_slice(), [Effect::RunAction(Action::Launch { .. })]),
            "{eff:?}"
        );
        assert_eq!(s.pill_theme(), Some("memphis"));
        assert!(!s.menu_open());
        // E com o menu fechado, um novo teste é aceito.
        assert!(
            !s.handle(DaemonEvent::ThemeTest(theme_under_test(), None))
                .is_empty()
        );
    }

    #[test]
    fn ctl_menu_sobre_ctl_menu_ignora_o_desfecho_do_substituido() {
        let mut s = State::new(Config::default()).0;
        s.handle(ctl(CtlCommand::OpenMenu));
        let first = s.menu_generation;
        assert_eq!(s.handle(ctl(CtlCommand::OpenMenu)), vec![opened(&s, false)]);
        assert_ne!(s.menu_generation, first);
        // O `Cancelled` do primeiro, mandado pelo overlay ao abrir o segundo.
        assert!(
            s.handle(DaemonEvent::Menu {
                generation: first,
                outcome: MenuOutcome::Cancelled,
            })
            .is_empty()
        );
        assert!(s.menu_open(), "o segundo continua aberto");
        // Uma escolha atrasada do substituído também não executa nada: decisão consciente (o
        // usuário escolheu, mas num menu que já saiu da tela); o `handle` a registra em info.
        assert!(
            s.handle(DaemonEvent::Menu {
                generation: first,
                outcome: MenuOutcome::Selected(vec![0]),
            })
            .is_empty()
        );
        assert!(s.menu_open());
        s.handle(outcome(&s, MenuOutcome::Cancelled));
        assert!(!s.menu_open());
    }

    #[test]
    fn sem_overlay_o_menu_pedido_fecha_na_hora() {
        let mut s = State::new(Config::default()).0;
        // Gesto: o `LongEnd` depois não solta nada, e o menu não fica "aberto" para sempre.
        let eff = s.handle(DaemonEvent::LongStart(Back));
        let [Effect::OpenMenu { generation, .. }] = eff.as_slice() else {
            panic!("esperava a abertura: {eff:?}");
        };
        assert!(s.menu_unavailable(*generation).is_empty());
        assert!(!s.menu_open());
        assert!(s.handle(DaemonEvent::LongEnd(Back)).is_empty());
        // Teste de tema: encerra o teste (os temas voltam).
        let eff = s.handle(DaemonEvent::ThemeTest(theme_under_test(), None));
        let [Effect::OpenThemeTest { generation, .. }] = eff.as_slice() else {
            panic!("esperava o teste: {eff:?}");
        };
        assert_eq!(s.menu_unavailable(*generation), vec![Effect::EndThemeTest]);
        assert!(!s.menu_open());
        assert!(s.theme_test_expired().is_empty());
    }

    #[test]
    fn start_applies_disabled_roles() {
        let mut c = Config::default();
        c.buttons.forward = ButtonRole::Disabled;
        let (_, eff) = State::new(c);
        assert_eq!(
            eff,
            vec![
                Effect::SetLongPress(Back, true),
                Effect::SetLongPress(Forward, false)
            ]
        );
    }

    #[test]
    fn default_roles_held_menu_and_dictation_start_stop() {
        let (mut s, _) = State::new(Config::default());
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![opened(&s, true)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::ReleaseHeldMenu]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::StopDictation(def())]
        );
        assert!(
            s.handle(DaemonEvent::LongEnd(Forward)).is_empty(),
            "sem início, nada"
        );
    }

    #[test]
    fn roles_are_symmetric() {
        let mut s = with_roles(
            ButtonRole::dictation(PostProcess),
            ButtonRole::RadialMenu { menu: None },
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![opened(&s, true)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![Effect::StartDictation(PostProcess)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::StopDictation(PostProcess)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseHeldMenu]
        );
        let mut s = with_roles(ButtonRole::Disabled, ButtonRole::Disabled);
        assert!(s.handle(DaemonEvent::LongStart(Back)).is_empty());
        assert!(s.handle(DaemonEvent::LongEnd(Back)).is_empty());
    }

    #[test]
    fn stop_toggle_uses_the_mode_that_started_even_after_reload() {
        let (mut s, _) = State::new(Config::default());
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        let mut c = Config::default();
        c.buttons.forward = ButtonRole::dictation(PostProcess);
        s.apply_config(c);
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::StopDictation(def())],
            "parar com o modo que começou"
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(PostProcess)]
        );
    }

    #[test]
    fn reload_mid_menu_keeps_menu_role() {
        let (mut s, _) = State::new(Config::default());
        s.handle(DaemonEvent::LongStart(Back));
        let mut c = Config::default();
        c.buttons.back = ButtonRole::dictation(PostProcess);
        s.apply_config(c);
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::ReleaseHeldMenu]
        );
    }

    #[test]
    fn second_button_never_toggles_dictation_started_by_the_first() {
        let mut s = with_roles(
            ButtonRole::dictation(Plain),
            ButtonRole::dictation(PostProcess),
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![Effect::StartDictation(Plain)]
        );
        assert!(s.handle(DaemonEvent::LongStart(Forward)).is_empty());
        assert!(s.handle(DaemonEvent::LongEnd(Forward)).is_empty());
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::StopDictation(Plain)]
        );
        // o mesmo para o menu
        let mut s = with_roles(
            ButtonRole::RadialMenu { menu: None },
            ButtonRole::RadialMenu { menu: None },
        );
        s.handle(DaemonEvent::LongStart(Back));
        assert!(s.handle(DaemonEvent::LongStart(Forward)).is_empty());
    }

    #[test]
    fn menu_selection_runs_the_item_action() {
        let leaf = |label: &str, a: Action| MenuItem {
            label: label.into(),
            icon: None,
            action: Some(a),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        };
        let copy = Action::Keys {
            combo: "ctrl+c".into(),
        };
        let c = Config {
            menu: Menu {
                items: vec![
                    leaf("Copiar", copy.clone()),
                    MenuItem {
                        label: "Sub".into(),
                        icon: None,
                        action: None,
                        items: vec![leaf("Ditado", Action::Dictation { mode: Plain })],
                        description: None,
                        theme: None,
                        highlight: None,
                        key: None,
                        pad_button: None,
                    },
                ],
            },
            ..Config::default()
        };
        let (mut s, _) = State::new(c);
        let sel = |s: &State, p: Vec<usize>| outcome(s, MenuOutcome::Selected(p));
        assert_eq!(s.handle(sel(&s, vec![0])), vec![Effect::RunAction(copy)]);
        assert_eq!(
            s.handle(sel(&s, vec![1, 0])),
            vec![Effect::StartDictation(Plain)],
            "ditado do menu: o mesmo início do ctl"
        );
        assert_eq!(
            s.handle(sel(&s, vec![1, 0])),
            vec![Effect::StopDictation(Plain)],
            "de novo: para o que está em andamento"
        );
        assert!(s.handle(sel(&s, vec![1])).is_empty(), "submenu não é ação");
        assert!(s.handle(sel(&s, vec![9])).is_empty(), "caminho inválido");
        assert!(s.handle(outcome(&s, MenuOutcome::Cancelled)).is_empty());
    }

    #[test]
    fn menu_closed_by_selection_makes_late_long_end_a_no_op() {
        let (mut s, _) = State::new(Config::default());
        s.handle(DaemonEvent::LongStart(Back));
        s.handle(outcome(&s, MenuOutcome::Cancelled));
        assert!(s.handle(DaemonEvent::LongEnd(Back)).is_empty());
    }

    #[test]
    fn input_error_closes_menu_and_cancels_button_dictation() {
        let (mut s, _) = State::new(Config::default());
        s.handle(DaemonEvent::LongStart(Forward));
        assert_eq!(
            s.handle(input_died()),
            vec![Effect::CloseMenu, Effect::CancelDictation]
        );
        assert!(
            s.handle(DaemonEvent::LongEnd(Forward)).is_empty(),
            "nada a parar"
        );
        // sem ditado: só fecha o menu
        assert_eq!(s.handle(input_died()), vec![Effect::CloseMenu]);
        // erros de outras integrações não mexem em nada
        s.handle(DaemonEvent::LongStart(Forward));
        assert!(
            s.handle(DaemonEvent::IntegrationError {
                source: "overlay",
                message: "x".into()
            })
            .is_empty()
        );
    }

    #[test]
    fn lock_closes_menu_cancels_dictation_releases_grab() {
        let (mut s, _) = State::new(Config::default());
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![opened(&s, true)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        let late_selection = outcome(&s, MenuOutcome::Selected(vec![0]));
        let effects = s.handle(DaemonEvent::SessionLocked);
        assert_eq!(
            effects,
            vec![
                Effect::SetSessionPaused(true),
                Effect::CloseMenu,
                Effect::CancelDictation,
            ]
        );
        assert!(!s.menu_open());
        assert_eq!(s.indicator(), Indicator::Paused);
        assert!(s.handle(DaemonEvent::LongEnd(Forward)).is_empty());
        assert!(s.handle(DaemonEvent::SessionLocked).is_empty());
        s.handle(DaemonEvent::SessionUnlocked);
        assert!(s.handle(late_selection).is_empty());
    }

    #[test]
    fn unlock_resumes() {
        let (mut s, _) = State::new(Config::default());
        s.handle(DaemonEvent::SessionLocked);
        assert!(s.handle(DaemonEvent::LongStart(Back)).is_empty());
        assert!(s.handle(DaemonEvent::LongStart(Forward)).is_empty());
        assert!(s.handle(ctl(CtlCommand::OpenMenu)).is_empty());
        assert!(s.handle(ctl(CtlCommand::DictateToggle)).is_empty());
        assert_eq!(
            s.handle(DaemonEvent::SessionUnlocked),
            vec![Effect::SetSessionPaused(false)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![opened(&s, true)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
    }

    #[test]
    fn sleep_and_wake_pause_and_resume() {
        let (mut s, _) = State::new(Config::default());
        assert_eq!(
            s.handle(DaemonEvent::Sleeping),
            vec![
                Effect::SetSessionPaused(true),
                Effect::CloseMenu,
                Effect::CancelDictation,
            ]
        );
        assert!(s.handle(DaemonEvent::LongStart(Back)).is_empty());
        assert!(s.handle(DaemonEvent::SessionLocked).is_empty());
        assert!(s.handle(DaemonEvent::Woke).is_empty());
        assert_eq!(s.indicator(), Indicator::Paused);
        assert!(s.handle(DaemonEvent::LongStart(Back)).is_empty());
        s.handle(ctl(CtlCommand::Pause));
        assert_eq!(
            s.handle(DaemonEvent::SessionUnlocked),
            vec![Effect::SetSessionPaused(false)]
        );
        assert_eq!(s.indicator(), Indicator::Paused);
        assert!(s.handle(DaemonEvent::LongStart(Back)).is_empty());
        s.handle(ctl(CtlCommand::Resume));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![opened(&s, true)]
        );

        let (mut s, _) = State::new(Config::default());
        s.handle(DaemonEvent::Sleeping);
        assert_eq!(
            s.handle(DaemonEvent::Woke),
            vec![Effect::SetSessionPaused(false)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![opened(&s, true)]
        );
    }

    #[test]
    fn quit_closes_menu_cancels_dictation_then_quits() {
        let (mut s, _) = State::new(Config::default());
        assert_eq!(
            s.handle(ctl(CtlCommand::Quit)),
            vec![Effect::CloseMenu, Effect::Quit]
        );
        s.handle(DaemonEvent::LongStart(Forward));
        assert_eq!(
            s.handle(ctl(CtlCommand::Quit)),
            vec![Effect::CloseMenu, Effect::CancelDictation, Effect::Quit]
        );
    }

    #[test]
    fn ctl_commands() {
        let (mut s, _) = State::new(Config::default());
        assert_eq!(
            s.handle(ctl(CtlCommand::Pause)),
            vec![Effect::SetEnabled(false)]
        );
        assert!(s.handle(ctl(CtlCommand::Pause)).is_empty());
        assert_eq!(
            s.handle(ctl(CtlCommand::Toggle)),
            vec![Effect::SetEnabled(true)]
        );
        assert_eq!(
            s.handle(ctl(CtlCommand::Toggle)),
            vec![Effect::SetEnabled(false)]
        );
        assert_eq!(
            s.handle(ctl(CtlCommand::Resume)),
            vec![Effect::SetEnabled(true)]
        );
        assert!(s.handle(ctl(CtlCommand::Resume)).is_empty());
        assert_eq!(
            s.handle(ctl(CtlCommand::ReloadConfig)),
            vec![Effect::ReloadConfig]
        );
        assert_eq!(s.handle(ctl(CtlCommand::OpenMenu)), vec![opened(&s, false)]);
    }

    /// Configuração de quem escolheu desligar os gestos em tela cheia e nos jogos da Steam.
    fn blocking_config() -> Config {
        let mut config = Config::default();
        config.input.disable_in_fullscreen = true;
        config.input.game_apps = vec!["steam_app_*".into()];
        config
    }

    #[test]
    fn fullscreen_and_excluded_apps_disable_until_they_leave() {
        let mut c = blocking_config();
        c.input.excluded_apps = vec!["steam_app_1".into()];
        let (mut s, _) = State::new(c);
        assert_eq!(
            s.handle(window("mpv", true)),
            vec![Effect::SetEnabled(false)]
        );
        assert!(
            s.handle(window("steam_app_1", false)).is_empty(),
            "continua bloqueado"
        );
        assert_eq!(
            s.handle(window("firefox", false)),
            vec![Effect::SetEnabled(true)]
        );
        // Padrão: tela cheia não bloqueia
        let mut c = blocking_config();
        c.input.disable_in_fullscreen = false;
        let (mut s, _) = State::new(c);
        assert!(s.handle(window("mpv", true)).is_empty());
    }

    #[test]
    fn manual_pause_and_window_block_combine() {
        let (mut s, _) = State::new(blocking_config());
        // pausa manual, depois tela cheia, depois sai da tela cheia: continua pausado
        assert_eq!(
            s.handle(ctl(CtlCommand::Pause)),
            vec![Effect::SetEnabled(false)]
        );
        assert!(s.handle(window("mpv", true)).is_empty());
        assert!(
            s.handle(window("kate", false)).is_empty(),
            "a janela não desfaz a pausa manual"
        );
        assert_eq!(
            s.handle(ctl(CtlCommand::Resume)),
            vec![Effect::SetEnabled(true)]
        );
        // tela cheia, depois resume (sem pausa): continua bloqueado pela janela
        assert_eq!(
            s.handle(window("mpv", true)),
            vec![Effect::SetEnabled(false)]
        );
        assert!(
            s.handle(ctl(CtlCommand::Resume)).is_empty(),
            "resume não desfaz o bloqueio da janela"
        );
        assert!(s.handle(ctl(CtlCommand::Pause)).is_empty());
        assert!(s.handle(window("kate", false)).is_empty(), "ainda pausado");
        assert_eq!(
            s.handle(ctl(CtlCommand::Toggle)),
            vec![Effect::SetEnabled(true)]
        );
    }

    #[test]
    fn indicator_prefers_manual_pause_over_window_block() {
        let (mut s, _) = State::new(blocking_config());
        assert_eq!(s.indicator(), Indicator::Active);
        s.handle(window("mpv", true));
        assert_eq!(s.indicator(), Indicator::Blocked);
        s.handle(ctl(CtlCommand::Pause));
        assert_eq!(s.indicator(), Indicator::Paused, "pausa manual vence");
        s.handle(ctl(CtlCommand::Resume));
        assert_eq!(
            s.indicator(),
            Indicator::Blocked,
            "volta ao bloqueio da janela"
        );
        s.handle(window("kate", false));
        assert_eq!(s.indicator(), Indicator::Active);
        // reload que deixa de bloquear tela cheia
        s.handle(window("mpv", true));
        let mut c = blocking_config();
        c.input.disable_in_fullscreen = false;
        s.apply_config(c);
        assert_eq!(s.indicator(), Indicator::Active);
    }

    #[test]
    fn reload_emits_threshold_roles_device_and_window_rule_changes() {
        let (mut s, _) = State::new(blocking_config());
        s.handle(window("mpv", true));
        let mut c = blocking_config();
        c.input.long_press_ms = 400;
        c.input.disable_in_fullscreen = false;
        c.input.device = Some("/dev/input/by-id/x".into());
        c.buttons.back = ButtonRole::Disabled;
        assert_eq!(
            s.apply_config(c.clone()),
            vec![
                Effect::SetThreshold(400),
                Effect::RestartNeeded,
                Effect::SetLongPress(Back, false),
                Effect::SetEnabled(true),
            ]
        );
        assert!(s.apply_config(c).is_empty(), "nada mudou");
    }

    fn leaf(label: &str, combo: &str) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::Keys {
                combo: combo.into(),
            }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        }
    }

    /// Perfil do Konsole com menu próprio e o avançar desligado; o Steam desligado.
    fn with_profiles() -> Config {
        let toml = r#"
[[profiles]]
name = "terminal"
apps = ["org.kde.konsole"]
buttons = { forward = { type = "disabled" } }

[[profiles.menu.items]]
label = "Colar"
action = { type = "keys", combo = "ctrl+shift+v" }

[[profiles]]
apps = ["steam"]
disabled = true
"#;
        Config::from_toml_str(toml).expect("config de teste")
    }

    #[test]
    fn active_window_switches_profile_menu_and_roles() {
        let (mut s, eff) = State::new(with_profiles());
        assert_eq!(
            eff,
            vec![
                Effect::SetLongPress(Back, true),
                Effect::SetLongPress(Forward, true)
            ]
        );
        assert_eq!(
            s.handle(window("org.kde.konsole", false)),
            vec![Effect::SetLongPress(Forward, false)]
        );
        let konsole_menu = Menu {
            items: vec![leaf("Colar", "ctrl+shift+v")],
        };
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![Effect::OpenMenu {
                held: true,
                menu: konsole_menu,
                theme: None,
                generation: 1,
            }]
        );
        assert!(s.handle(DaemonEvent::LongStart(Forward)).is_empty());
        // De volta a um app sem perfil: papéis e menu globais.
        assert_eq!(
            s.handle(window("firefox", false)),
            vec![Effect::SetLongPress(Forward, true)]
        );
        assert_eq!(s.handle(ctl(CtlCommand::OpenMenu)), vec![opened(&s, false)]);
        // Perfil desligado: bloqueia como um app excluído.
        assert_eq!(
            s.handle(window("steam", false)),
            vec![Effect::SetEnabled(false)]
        );
        assert_eq!(s.indicator(), Indicator::Blocked);
    }

    #[test]
    fn selection_uses_the_menu_that_was_shown() {
        let (mut s, _) = State::new(with_profiles());
        s.handle(window("org.kde.konsole", false));
        s.handle(ctl(CtlCommand::OpenMenu));
        // O foco muda com o menu aberto; a escolha continua valendo para o menu mostrado.
        s.handle(window("firefox", false));
        assert_eq!(
            s.handle(outcome(&s, MenuOutcome::Selected(vec![0]))),
            vec![Effect::RunAction(Action::Keys {
                combo: "ctrl+shift+v".into()
            })]
        );
    }

    #[test]
    fn games_glob_blocks_and_pause_keeps_precedence() {
        let (mut s, _) = State::new(blocking_config());
        assert_eq!(
            s.handle(window("steam_app_570", false)),
            vec![Effect::SetEnabled(false)]
        );
        s.handle(ctl(CtlCommand::Pause));
        assert_eq!(s.indicator(), Indicator::Paused);
        assert!(s.handle(window("kate", false)).is_empty(), "ainda pausado");
        assert_eq!(s.indicator(), Indicator::Paused);
    }

    fn mode(id: &str) -> DictationMode {
        DictationMode::parse(id).expect("modo")
    }

    #[test]
    fn profile_sets_the_dictation_mode_of_the_button() {
        let toml = r#"
[[profiles]]
apps = ["org.kde.konsole"]
buttons = { forward = { type = "dictation", mode = "programacao" } }
"#;
        let (mut s, _) = State::new(Config::from_toml_str(toml).expect("config"));
        s.handle(window("org.kde.konsole", false));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(mode("programacao"))]
        );
        // A janela muda no meio do gesto: para com o modo que começou.
        s.handle(window("org.kde.kate", false));
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::StopDictation(mode("programacao"))]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())],
            "fora do perfil, o modo global"
        );
    }

    #[test]
    fn clip_clear_is_forwarded_and_does_not_touch_gestures() {
        let (mut s, _) = State::new(Config::default());
        s.handle(DaemonEvent::LongStart(Forward));
        assert_eq!(
            s.handle(ctl(CtlCommand::ClipClear)),
            vec![Effect::ClearClipHistory]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::StopDictation(def())],
            "o ditado em andamento segue"
        );
        assert!(s.clipboard().enabled);
    }

    #[test]
    fn ctl_clip_opens_the_history_window_even_when_paused() {
        let (mut s, _) = State::new(Config::default());
        s.handle(ctl(CtlCommand::Pause));
        assert_eq!(
            s.handle(ctl(CtlCommand::ClipHistory)),
            vec![Effect::RunAction(Action::ClipboardHistory)]
        );
    }

    #[test]
    fn button_without_mode_uses_default_mode_and_explicit_mode_wins() {
        let toml = r#"
[dictation]
default_mode = "corrigido"
[buttons]
back = { type = "dictation", mode = "plain" }
forward = { type = "dictation" }
[[profiles]]
apps = ["org.kde.konsole"]
buttons = { forward = { type = "dictation", mode = "programacao" } }
"#;
        let (mut s, _) = State::new(Config::from_toml_str(toml).expect("config"));
        // Sem `mode`: o `dictation.default_mode`.
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(mode("corrigido"))]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::StopDictation(mode("corrigido"))]
        );
        // `plain` explícito continua `Plain`.
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![Effect::StartDictation(Plain)]
        );
        s.handle(DaemonEvent::LongEnd(Back));
        // O perfil com modo próprio vence o padrão.
        s.handle(window("org.kde.konsole", false));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(mode("programacao"))]
        );
        s.handle(DaemonEvent::LongEnd(Forward));
        // O padrão muda na recarga: o botão sem modo acompanha.
        s.handle(window("org.kde.kate", false));
        let reloaded = toml.replace("corrigido", "topicos");
        s.apply_config(Config::from_toml_str(&reloaded).expect("config"));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(mode("topicos"))]
        );
    }

    #[test]
    fn ctl_dictate_uses_the_gesture_path_and_stops_with_the_same_mode() {
        let toml = r#"
[dictation]
default_mode = "corrigido"
"#;
        let (mut s, _) = State::new(Config::from_toml_str(toml).expect("config"));
        let dictate = |m| ctl(CtlCommand::Dictate(m));
        assert_eq!(
            s.handle(dictate(Some(mode("topicos")))),
            vec![Effect::StartDictation(mode("topicos"))]
        );
        // Já há ditado: outro início pelo ctl ou pela bandeja não vira toggle de parada (o
        // longo de um botão conclui de propósito: veja `side_buttons_conclude_toggle_dictation`).
        assert!(s.handle(dictate(None)).is_empty());
        // Reload no meio: para com o modo que começou.
        s.apply_config(Config::default());
        assert_eq!(
            s.handle(ctl(CtlCommand::DictateStop)),
            vec![Effect::StopDictation(mode("topicos"))]
        );
        assert!(
            s.handle(ctl(CtlCommand::DictateStop)).is_empty(),
            "nada a parar"
        );
        // Sem modo: o `dictation.default_mode` em vigor.
        s.apply_config(Config::from_toml_str(toml).expect("config"));
        assert_eq!(
            s.handle(dictate(None)),
            vec![Effect::StartDictation(mode("corrigido"))]
        );
        assert_eq!(
            s.handle(ctl(CtlCommand::DictateStop)),
            vec![Effect::StopDictation(mode("corrigido"))]
        );
        // Modo que não existe na configuração: recusado.
        assert!(s.handle(dictate(Some(mode("inexistente")))).is_empty());
    }

    #[test]
    fn tray_toggle_and_cancel_cover_ctl_and_button_dictation() {
        let (mut s, _) = State::new(Config::default());
        let toggle = || ctl(CtlCommand::DictateToggle);
        assert_eq!(s.handle(toggle()), vec![Effect::StartDictation(def())]);
        assert_eq!(s.handle(toggle()), vec![Effect::StopDictation(def())]);
        // Ditado do botão: a bandeja não o alterna (nem para nem começa outro).
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        assert!(s.handle(toggle()).is_empty());
        // Cancelar vale para qualquer origem; o `LongEnd` atrasado não faz nada.
        let cancel = vec![Effect::RunAction(Action::DictationCancel)];
        assert_eq!(s.handle(ctl(CtlCommand::DictateCancel)), cancel);
        assert!(s.handle(DaemonEvent::LongEnd(Forward)).is_empty());
        assert_eq!(s.handle(toggle()), vec![Effect::StartDictation(def())]);
        assert_eq!(s.handle(ctl(CtlCommand::DictateCancel)), cancel);
        assert!(s.handle(ctl(CtlCommand::DictateStop)).is_empty());
        // Sair com ditado do ctl cancela antes do `Quit`.
        s.handle(toggle());
        assert_eq!(
            s.handle(ctl(CtlCommand::Quit)),
            vec![Effect::CloseMenu, Effect::CancelDictation, Effect::Quit]
        );
    }

    /// Menu com "Ditado (corrigido)" e "Cancelar ditado".
    fn menu_with_dictation() -> State {
        let leaf = |label: &str, a: Action| MenuItem {
            label: label.into(),
            icon: None,
            action: Some(a),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        };
        let c = Config {
            menu: Menu {
                items: vec![
                    leaf(
                        "Ditado",
                        Action::Dictation {
                            mode: mode("corrigido"),
                        },
                    ),
                    leaf("Cancelar", Action::DictationCancel),
                ],
            },
            ..Config::default()
        };
        State::new(c).0
    }

    fn select(s: &State, path: usize) -> DaemonEvent {
        outcome(s, MenuOutcome::Selected(vec![path]))
    }

    #[test]
    fn dictation_chosen_by_menu_or_ctl_is_remembered_for_repeat() {
        let mut s = menu_with_dictation();
        let chosen = |mode| Some(Action::Dictation { mode });
        s.handle(select(&s, 0));
        assert_eq!(s.take_chosen(), chosen(mode("corrigido")));
        assert_eq!(s.take_chosen(), None);
        // Cancelar não é lembrado.
        s.handle(select(&s, 1));
        assert_eq!(s.take_chosen(), None);
        s.handle(ctl(CtlCommand::DictateToggle));
        assert_eq!(s.take_chosen(), chosen(def()));
        s.handle(ctl(CtlCommand::DictateStop));
        s.handle(ctl(CtlCommand::Dictate(Some(mode("topicos")))));
        assert_eq!(s.take_chosen(), chosen(mode("topicos")));
        s.handle(ctl(CtlCommand::DictateStop));
        // Gesto do botão não é escolha de menu.
        s.handle(DaemonEvent::LongStart(Forward));
        assert_eq!(s.take_chosen(), None);
    }

    #[test]
    fn menu_dictation_keeps_ctl_state_in_step() {
        // O menu parou o ditado do ctl: o `dictate-toggle` seguinte começa um novo, em vez de
        // mandar uma parada que, sem gravação, abriria o microfone.
        let mut s = menu_with_dictation();
        let toggle = || ctl(CtlCommand::DictateToggle);
        assert_eq!(s.handle(toggle()), vec![Effect::StartDictation(def())]);
        assert_eq!(s.handle(select(&s, 0)), vec![Effect::StopDictation(def())]);
        assert_eq!(s.handle(toggle()), vec![Effect::StartDictation(def())]);
        // Cancelar pelo menu esquece o ditado do ctl.
        assert_eq!(
            s.handle(select(&s, 1)),
            vec![Effect::RunAction(Action::DictationCancel)]
        );
        assert!(s.handle(ctl(CtlCommand::DictateStop)).is_empty());
        // O menu começou: o `dictate-toggle` para, com o modo do item.
        assert_eq!(
            s.handle(select(&s, 0)),
            vec![Effect::StartDictation(mode("corrigido"))]
        );
        assert_eq!(
            s.handle(toggle()),
            vec![Effect::StopDictation(mode("corrigido"))]
        );
        // Ditado do botão parado pelo menu: o `LongEnd` não faz nada.
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        assert_eq!(s.handle(select(&s, 0)), vec![Effect::StopDictation(def())]);
        assert!(s.handle(DaemonEvent::LongEnd(Forward)).is_empty());
        // Ditado do botão cancelado pelo menu: idem.
        s.handle(DaemonEvent::LongStart(Forward));
        s.handle(select(&s, 1));
        assert!(s.handle(DaemonEvent::LongEnd(Forward)).is_empty());
    }

    #[test]
    fn side_buttons_conclude_toggle_dictation() {
        // Ditado começado pelo menu (modo alternância): o voltar curto conclui e não volta.
        let mut s = menu_with_dictation();
        assert!(!s.click_capture());
        assert_eq!(
            s.handle(select(&s, 0)),
            vec![Effect::StartDictation(mode("corrigido"))]
        );
        assert!(
            s.click_capture(),
            "gravando: a captura retém o clique curto"
        );
        assert_eq!(
            s.handle(DaemonEvent::CapturedClick(Back)),
            vec![Effect::StopDictation(mode("corrigido"))],
            "conclui; nenhum clique sintetizado"
        );
        assert!(!s.click_capture(), "fora da gravação, o voltar é normal");
        // Corrida: um clique retido que chega depois do fim é devolvido ao app.
        assert_eq!(
            s.handle(DaemonEvent::CapturedClick(Back)),
            vec![Effect::ReplayClick(Back)]
        );
        // O avançar curto também conclui.
        s.handle(ctl(CtlCommand::Dictate(None)));
        assert_eq!(
            s.handle(DaemonEvent::CapturedClick(Forward)),
            vec![Effect::StopDictation(def())]
        );
        // O longo do voltar durante a gravação conclui e não abre o menu; o `LongEnd` dele não
        // faz nada, e o próximo longo volta a abrir o menu.
        s.handle(ctl(CtlCommand::DictateToggle));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Back)),
            vec![Effect::StopDictation(def())]
        );
        assert!(s.handle(DaemonEvent::LongEnd(Back)).is_empty());
        assert!(matches!(
            s.handle(DaemonEvent::LongStart(Back))[..],
            [Effect::OpenMenu { held: true, .. }]
        ));
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::ReleaseHeldMenu]
        );
        // O longo do avançar (papel de ditado) também conclui, sem começar outro.
        s.handle(ctl(CtlCommand::DictateToggle));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StopDictation(def())]
        );
        assert!(s.handle(DaemonEvent::LongEnd(Forward)).is_empty());
        assert!(!s.click_capture());
    }

    #[test]
    fn push_to_talk_is_unchanged_by_click_capture() {
        let (mut s, _) = State::new(Config::default());
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        assert!(!s.click_capture(), "segurando o botão: nada é retido");
        // Um clique retido (corrida improvável) não para o push-to-talk: volta ao app.
        assert_eq!(
            s.handle(DaemonEvent::CapturedClick(Back)),
            vec![Effect::ReplayClick(Back)]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::StopDictation(def())]
        );
    }

    #[test]
    fn stuck_toggle_dictation_releases_the_capture() {
        let started = |recording| DaemonEvent::DictationStart { recording };
        let (mut s, _) = State::new(Config::default());
        // Cancelado (bandeja/ctl/menu). Cada início recebe o seu resultado, como na vida real.
        s.handle(ctl(CtlCommand::DictateToggle));
        s.handle(started(true));
        s.handle(ctl(CtlCommand::DictateCancel));
        assert!(!s.click_capture());
        // Início recusado ou Handy fora do ar.
        s.handle(ctl(CtlCommand::DictateToggle));
        s.handle(started(false));
        assert!(!s.click_capture());
        // Um erro atrasado do Handy (de um ditado anterior, pela fila do worker) não apaga o
        // ditado atual: o início que falha já chega como `DictationStart { recording: false }`.
        s.handle(ctl(CtlCommand::DictateToggle));
        s.handle(started(true));
        assert!(
            s.handle(DaemonEvent::IntegrationError {
                source: "dictation",
                message: "x".into()
            })
            .is_empty()
        );
        assert!(s.click_capture());
        s.handle(ctl(CtlCommand::DictateCancel));
        assert!(!s.click_capture());
        // A captura morreu: cancela e solta.
        s.handle(ctl(CtlCommand::DictateToggle));
        assert_eq!(
            s.handle(input_died()),
            vec![Effect::CloseMenu, Effect::CancelDictation]
        );
        assert!(!s.click_capture());
        // Sair.
        s.handle(ctl(CtlCommand::DictateToggle));
        assert_eq!(
            s.handle(ctl(CtlCommand::Quit)),
            vec![Effect::CloseMenu, Effect::CancelDictation, Effect::Quit]
        );
        assert!(!s.click_capture());
    }

    #[test]
    fn refused_ctl_dictate_is_forgotten() {
        let (mut s, _) = State::new(Config::default());
        let started = |recording| DaemonEvent::DictationStart { recording };
        assert_eq!(
            s.handle(ctl(CtlCommand::DictateToggle)),
            vec![Effect::StartDictation(def())]
        );
        // A thread de trabalho recusou (reescrita em andamento): nada ficou gravando.
        assert!(s.handle(started(false)).is_empty());
        assert_eq!(
            s.handle(ctl(CtlCommand::DictateToggle)),
            vec![Effect::StartDictation(def())],
            "o próximo toggle começa, não para"
        );
        assert!(s.handle(started(true)).is_empty());
        assert_eq!(
            s.handle(ctl(CtlCommand::DictateToggle)),
            vec![Effect::StopDictation(def())]
        );
        // Botões não ficam travados por um ditado do ctl que não começou.
        s.handle(ctl(CtlCommand::DictateToggle));
        s.handle(started(false));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        // Resultado atrasado de um início antigo não apaga o ditado mais novo.
        s.handle(started(true));
        s.handle(DaemonEvent::LongEnd(Forward));
        s.handle(ctl(CtlCommand::DictateToggle)); // A (pendente)
        s.handle(ctl(CtlCommand::DictateToggle)); // para A
        s.handle(ctl(CtlCommand::DictateToggle)); // B (pendente)
        assert!(s.handle(started(false)).is_empty(), "A falhou");
        assert_eq!(
            s.handle(ctl(CtlCommand::DictateToggle)),
            vec![Effect::StopDictation(def())],
            "B continua em andamento"
        );
    }

    #[test]
    fn hook_plan_follows_session_mode_and_provider() {
        let c = DictationConfig::default();
        assert_eq!(
            plan_hook(&c, None, "org.kde.kate"),
            HookPlan::Untouched {
                app: AppKind::Other
            }
        );
        assert_eq!(
            plan_hook(&c, Some(Plain), "org.kde.kate"),
            HookPlan::Local {
                mode: "raw".into(),
                app: AppKind::Other
            }
        );
        assert_eq!(
            plan_hook(&c, Some(PostProcess), "org.kde.konsole"),
            HookPlan::Local {
                mode: "post_process".into(),
                app: AppKind::Terminal
            },
            "o pós-processamento é do Handy"
        );
        let HookPlan::Rewrite {
            spec,
            provider,
            app,
        } = plan_hook(&c, Some(mode("topicos")), "org.kde.kate")
        else {
            panic!("tópicos reescreve");
        };
        assert_eq!(spec.id, "topicos");
        assert_eq!(provider, "chatgpt");
        assert_eq!(app, AppKind::Other);
        // Modo apagado num reload entre a gravação e o hook: sem reescrita.
        assert_eq!(
            plan_hook(&c, Some(mode("sumiu")), "kitty"),
            HookPlan::Local {
                mode: "sumiu".into(),
                app: AppKind::Terminal
            }
        );
    }

    #[test]
    fn terminal_apps_come_from_config_and_flatten_line_breaks() {
        let mut c = DictationConfig::default();
        assert_eq!(app_kind(&c, "org.kde.konsole"), AppKind::Terminal);
        assert_eq!(app_kind(&c, "alacritty"), AppKind::Terminal, "sem caixa");
        assert_eq!(app_kind(&c, "org.kde.kate"), AppKind::Other);
        assert_eq!(app_kind(&c, ""), AppKind::Other);
        c.terminal_apps = vec!["com.mitchellh.ghostty".into()];
        assert_eq!(app_kind(&c, "org.kde.konsole"), AppKind::Other);
        assert_eq!(app_kind(&c, "com.mitchellh.ghostty"), AppKind::Terminal);

        let text = "git status\nrm -rf build\r\n";
        assert_eq!(
            local_output(text, AppKind::Terminal),
            "git status rm -rf build"
        );
        assert_eq!(
            local_output(text, AppKind::Other),
            "git status\nrm -rf build",
            "sem o \\n final mesmo fora do terminal"
        );
        assert_eq!(
            local_output("uma  linha só", AppKind::Terminal),
            "uma  linha só",
            "sem quebra, intacto"
        );
        // Modo normal, sem LLM: controles saem do mesmo jeito.
        assert_eq!(
            local_output("ls\u{1b}[201~; reboot\n", AppKind::Terminal),
            "ls; reboot"
        );
    }

    #[test]
    fn default_terminals_and_vscode_in_programming_mode() {
        let c = DictationConfig::default();
        for app in [
            "org.kde.yakuake",
            "com.mitchellh.ghostty",
            "org.wezfurlong.wezterm",
            "org.gnome.Ptyxis",
            "org.gnome.Console",
            "kgx",
            "XTerm",
        ] {
            assert_eq!(app_kind(&c, app), AppKind::Terminal, "{app}");
        }
        // VS Code: terminal só no modo programação (o foco pode estar no terminal integrado).
        assert_eq!(app_kind(&c, "code"), AppKind::Other);
        let HookPlan::Rewrite { app, .. } = plan_hook(&c, Some(mode("programacao")), "code") else {
            panic!("programação reescreve");
        };
        assert_eq!(app, AppKind::Terminal);
        let HookPlan::Rewrite { app, .. } = plan_hook(&c, Some(mode("topicos")), "codium") else {
            panic!("tópicos reescreve");
        };
        assert_eq!(app, AppKind::Other);
        assert_eq!(
            plan_hook(&c, None, "kitty"),
            HookPlan::Untouched {
                app: AppKind::Terminal
            }
        );
    }

    #[test]
    fn reload_reapplies_profile_for_the_current_window() {
        let (mut s, _) = State::new(Config::default());
        s.handle(window("org.kde.konsole", false));
        assert_eq!(
            s.apply_config(with_profiles()),
            vec![Effect::SetLongPress(Forward, false)]
        );
        assert_eq!(
            s.apply_config(Config::default()),
            vec![Effect::SetLongPress(Forward, true)]
        );
    }

    /// Raiz em `jellykit`: a gaveta 0 em `cyberpunk`, com um ditado e uma subgaveta sem tema;
    /// a gaveta 2 sem tema; o item 1 é uma ação na raiz.
    fn themed_config() -> Config {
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
        let dictate = MenuItem {
            action: Some(Action::Dictation { mode: Plain }),
            ..leaf("Ditar", "ctrl+d")
        };
        let menu = Menu {
            items: vec![
                drawer(
                    "Ditado 2",
                    Some("cyberpunk"),
                    vec![
                        dictate,
                        drawer("Mais", None, vec![leaf("Copiar", "ctrl+c")]),
                    ],
                ),
                leaf("Colar", "ctrl+v"),
                drawer("Sem tema", None, vec![leaf("Desfazer", "ctrl+z")]),
            ],
        };
        Config {
            theme: "jellykit".into(),
            menu,
            ..Config::default()
        }
    }

    /// Abre o menu com o botão voltar e escolhe `path`.
    fn choose(s: &mut State, path: &[usize]) -> Vec<Effect> {
        s.handle(DaemonEvent::LongStart(Back));
        s.handle(outcome(s, MenuOutcome::Selected(path.to_vec())))
    }

    #[test]
    fn pilula_usa_o_tema_da_gaveta_em_que_a_acao_foi_escolhida() {
        let mut s = State::new(themed_config()).0;
        assert_eq!(s.pill_theme(), None);
        // O ditado da gaveta em cyberpunk: a pílula da gravação no tema dela.
        assert_eq!(choose(&mut s, &[0, 0]), vec![Effect::StartDictation(Plain)]);
        assert_eq!(s.pill_theme(), Some("cyberpunk"));
        s.handle(ctl(CtlCommand::DictateStop));
        // A subgaveta sem tema herda o da gaveta de cima.
        choose(&mut s, &[0, 1, 0]);
        assert_eq!(s.pill_theme(), Some("cyberpunk"));
        // Na raiz e numa gaveta sem tema: o geral.
        choose(&mut s, &[1]);
        assert_eq!(s.pill_theme(), Some("jellykit"));
        choose(&mut s, &[2, 0]);
        assert_eq!(s.pill_theme(), Some("jellykit"));
        // O ditado pelo ctl (ou pela bandeja) volta ao geral.
        s.handle(ctl(CtlCommand::Dictate(None)));
        assert_eq!(s.pill_theme(), None);
    }

    /// As janelas do serviço (histórico, frases, prévia do Texto com IA, Pedir à IA, imagem
    /// fixada e Perguntar sobre a tela) abrem no tema de quem as abriu: o `pill_theme` que
    /// vai à fila antes do trabalho ([`crate::window_theme`] o resolve).
    #[test]
    fn window_actions_take_the_theme_of_the_level_that_opened_them() {
        let opens = [
            Action::ClipboardHistory,
            Action::Snippets,
            Action::Snippet {
                name: "assinatura".into(),
            },
            Action::TextAi {
                op: toolbox_core::action::TextAiOp::Corrigir,
                instruction: None,
            },
            Action::AskAi,
            Action::PinRegion,
            Action::AskScreen,
        ];
        let window = |a: &Action| MenuItem {
            action: Some(a.clone()),
            ..leaf("Janela", "ctrl+j")
        };
        let mut config = themed_config();
        // Gaveta "Ditado 2" (cyberpunk): uma janela de cada; a última com o tema próprio.
        let drawer = &mut config.menu.items[0].items;
        let first = drawer.len();
        drawer.extend(opens.iter().map(window));
        let mut own = window(&Action::ClipboardHistory);
        own.theme = Some("pixel".into());
        drawer.push(own);
        // Raiz (tema geral).
        let root = config.menu.items.len();
        config.menu.items.push(window(&Action::ClipboardHistory));
        let mut s = State::new(config).0;
        for (i, action) in opens.iter().enumerate() {
            let effects = choose(&mut s, &[0, first + i]);
            assert!(!effects.is_empty(), "{action:?}: nada abriu");
            assert_eq!(s.pill_theme(), Some("cyberpunk"), "{action:?}");
            // Aberta de novo pela bandeja ou pelo ctl: o geral.
            s.handle(DaemonEvent::RunAction(action.clone()));
            assert_eq!(s.pill_theme(), None, "{action:?} fora do menu");
        }
        // O tema do item vence o da gaveta; a abertura seguinte volta ao de quem abre.
        choose(&mut s, &[0, first + opens.len()]);
        assert_eq!(s.pill_theme(), Some("pixel"));
        choose(&mut s, &[root]);
        assert_eq!(s.pill_theme(), Some("jellykit"));
        s.handle(ctl(CtlCommand::ClipHistory));
        assert_eq!(s.pill_theme(), None);
    }

    /// Um item do menu escolhido pela busca do KRunner abre no tema do nível dele, como pelo
    /// radial; a ação solta (bandeja, "Repetir") continua no geral.
    #[test]
    fn krunner_menu_item_opens_in_the_theme_of_its_drawer() {
        let mut s = State::new(themed_config()).0;
        assert_eq!(
            s.handle(DaemonEvent::RunMenuAction {
                action: Action::Snippets,
                theme: "cyberpunk".into(),
            }),
            [Effect::RunAction(Action::Snippets)]
        );
        assert_eq!(s.pill_theme(), Some("cyberpunk"));
        s.handle(DaemonEvent::RunAction(Action::Snippets));
        assert_eq!(s.pill_theme(), None);
    }

    /// O atalho direto do modo mouse do controle não tem gaveta nem botão: abre no tema geral,
    /// e não no da gaveta usada antes.
    #[test]
    fn pad_mouse_shortcut_does_not_inherit_the_previous_drawer_theme() {
        let mut config = themed_config();
        config.menu.items[0].items.push(MenuItem {
            action: Some(Action::ClipboardHistory),
            ..leaf("Histórico", "ctrl+h")
        });
        let last = config.menu.items[0].items.len() - 1;
        let mut s = State::new(config).0;
        choose(&mut s, &[0, last]);
        assert_eq!(s.pill_theme(), Some("cyberpunk"));
        assert_eq!(
            s.handle(DaemonEvent::Pad(PadEvent::MouseAction(
                Action::ClipboardHistory
            ))),
            [Effect::RunAction(Action::ClipboardHistory)]
        );
        assert_eq!(s.pill_theme(), None);
    }

    #[test]
    fn review_action_theme_overrides_drawer_only_for_its_pill() {
        let mut config = themed_config();
        config.menu.items[0].items[0].theme = Some("pixel".into());
        assert!(config.validate().is_ok());
        let mut state = State::new(config).0;
        choose(&mut state, &[0, 0]);
        assert_eq!(state.pill_theme(), Some("pixel"));
        state.handle(ctl(CtlCommand::DictateStop));
        choose(&mut state, &[0, 1, 0]);
        assert_eq!(state.pill_theme(), Some("cyberpunk"));
    }

    #[test]
    fn botao_leva_o_tema_dele_ao_menu_e_a_pilula() {
        let mut c = themed_config();
        c.buttons.theme.back = Some("memphis".into());
        c.buttons.forward = ButtonRole::Dictation { mode: None };
        c.buttons.theme.forward = Some("bauhaus".into());
        let mut s = State::new(c).0;
        // O menu do botão voltar abre no tema dele.
        assert!(matches!(
            s.handle(DaemonEvent::LongStart(Back)).as_slice(),
            [Effect::OpenMenu { theme: Some(t), .. }] if t == "memphis"
        ));
        s.handle(outcome(&s, MenuOutcome::Cancelled));
        s.handle(DaemonEvent::LongEnd(Back));
        // O botão vence o geral...
        choose(&mut s, &[1]);
        assert_eq!(s.pill_theme(), Some("memphis"));
        choose(&mut s, &[2, 0]);
        assert_eq!(s.pill_theme(), Some("memphis"));
        // ...e a gaveta vence o botão.
        choose(&mut s, &[0, 1, 0]);
        assert_eq!(s.pill_theme(), Some("cyberpunk"));
        // O ditado do botão avançar usa o tema do botão avançar.
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::StartDictation(def())]
        );
        assert_eq!(s.pill_theme(), Some("bauhaus"));
        // O menu aberto pelo ctl não tem botão: tema geral.
        s.handle(DaemonEvent::LongEnd(Forward));
        assert!(matches!(
            s.handle(ctl(CtlCommand::OpenMenu)).as_slice(),
            [Effect::OpenMenu { theme: None, .. }]
        ));
    }

    #[test]
    fn action_chosen_outside_the_menu_runs_even_when_paused() {
        let (mut s, _) = State::new(Config::default());
        s.handle(ctl(CtlCommand::Pause));
        assert_eq!(
            s.handle(DaemonEvent::RunAction(Action::ClipboardHistory)),
            vec![Effect::RunAction(Action::ClipboardHistory)]
        );
        assert_eq!(s.pill_theme(), None);
    }

    #[test]
    fn volume_triggered_keeps_menu_open_until_release_or_cancel() {
        use toolbox_core::MediaOp;

        let mut config = Config::default();
        config.menu.items = vec![
            MenuItem {
                label: "Vol +".into(),
                icon: None,
                action: Some(Action::Media {
                    op: MediaOp::VolumeUp,
                }),
                items: vec![],
                description: None,
                theme: None,
                highlight: None,
                key: Some("u".into()),
                pad_button: None,
            },
            MenuItem {
                label: "Vol -".into(),
                icon: None,
                action: Some(Action::Media {
                    op: MediaOp::VolumeDown,
                }),
                items: vec![],
                description: None,
                theme: None,
                highlight: None,
                key: Some("d".into()),
                pad_button: None,
            },
        ];
        let mut s = State::new(config).0;
        let open = s.handle(DaemonEvent::LongStart(Back));
        let generation = match open.as_slice() {
            [Effect::OpenMenu { generation, .. }] => *generation,
            other => panic!("esperava OpenMenu, veio {other:?}"),
        };
        assert!(s.menu_open());

        // Disparar Vol + mantém o menu aberto e executa VolumeUp.
        let eff1 = s.handle(DaemonEvent::Menu {
            generation,
            outcome: MenuOutcome::Triggered {
                path: vec![0],
                action: None,
            },
        });
        assert_eq!(
            eff1,
            vec![Effect::RunAction(Action::Media {
                op: MediaOp::VolumeUp
            })]
        );
        assert!(s.menu_open());

        // Roda para baixo sobre Vol + envia ação sobreposta VolumeDown mantendo o menu aberto.
        let eff2 = s.handle(DaemonEvent::Menu {
            generation,
            outcome: MenuOutcome::Triggered {
                path: vec![0],
                action: Some(Action::Media {
                    op: MediaOp::VolumeDown,
                }),
            },
        });
        assert_eq!(
            eff2,
            vec![Effect::RunAction(Action::Media {
                op: MediaOp::VolumeDown
            })]
        );
        assert!(s.menu_open());

        // Soltar o botão lateral ainda envia ReleaseHeldMenu.
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Back)),
            vec![Effect::ReleaseHeldMenu]
        );
        // E o Cancelled do overlay finalmente fecha o estado.
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Cancelled,
            }),
            Vec::<Effect>::new()
        );
        assert!(!s.menu_open());
    }

    // Leva 3b, Task 12: seletor de janelas radial (sem Alt, foco ao soltar, centro cancela,
    // KWin indisponível não prende nada).
    #[test]
    fn radial_window_switcher_opens_radial_without_alt_focuses_window_and_never_sticks() {
        use toolbox_core::WindowSwitcher;

        let mut cfg = Config::default();
        cfg.buttons.forward = ButtonRole::Action {
            action: Action::Keys {
                combo: "Alt+Tab".into(),
            },
        };
        cfg.buttons.theme.forward = Some("cyberpunk".into());
        cfg.buttons.window_switcher.forward = WindowSwitcher::Radial;

        let (mut s, init) = State::new(cfg.clone());
        // No modo radial, a roda NÃO fica presa para Alt+Tab.
        assert!(
            !init.contains(&Effect::SetWheelHold(Forward, true)),
            "{init:?}"
        );

        // LongStart abre o seletor radial com o tema do botão e NÃO segura Alt.
        let eff = s.handle(DaemonEvent::LongStart(Forward));
        let generation = match eff.as_slice() {
            [
                Effect::OpenWindowSwitcher {
                    theme, generation, ..
                },
            ] => {
                assert_eq!(theme.as_deref(), Some("cyberpunk"));
                *generation
            }
            other => panic!("esperava OpenWindowSwitcher sem HoldShortcut, veio {other:?}"),
        };

        // Roda do mouse durante o seletor radial NÃO dispara TapShortcut.
        assert_eq!(
            s.handle(DaemonEvent::Wheel {
                button: Forward,
                steps: -1
            }),
            Vec::<Effect>::new()
        );

        // O main monta o menu sob demanda e entrega ao estado.
        let win_menu = Menu {
            items: vec![MenuItem {
                label: "Firefox".into(),
                icon: Some("firefox".into()),
                action: None,
                items: vec![
                    MenuItem {
                        label: "Docs".into(),
                        icon: Some("firefox".into()),
                        action: Some(Action::FocusWindow { id: "{w1}".into() }),
                        items: vec![],
                        description: None,
                        theme: None,
                        highlight: None,
                        key: None,
                        pad_button: None,
                    },
                    MenuItem {
                        label: "Email".into(),
                        icon: Some("firefox".into()),
                        action: Some(Action::FocusWindow { id: "{w2}".into() }),
                        items: vec![],
                        description: None,
                        theme: None,
                        highlight: None,
                        key: None,
                        pad_button: None,
                    },
                ],
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            }],
        };
        assert!(s.set_open_menu(generation, win_menu));
        assert!(s.menu_open());

        // Soltar o botão manda ReleaseHeldMenu (e NUNCA ReleaseShortcut).
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseHeldMenu]
        );

        // Overlay devolve a janela escolhida -> FocusWindow (nunca RunAction nem Repeat).
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Selected(vec![0, 1]),
            }),
            vec![Effect::FocusWindow {
                id: "{w2}".into(),
                bring_to_mouse: false,
            }]
        );
        assert!(!s.menu_open());
        assert_eq!(s.take_chosen(), None);

        // Com `window_to_mouse_monitor = true`, o seletor radial também pede para trazer a janela.
        let mut bring_cfg = cfg.clone();
        bring_cfg.input.window_to_mouse_monitor = true;
        s.apply_config(bring_cfg);
        let gen_bring = match s.handle(DaemonEvent::LongStart(Forward)).as_slice() {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("esperava OpenWindowSwitcher, veio {other:?}"),
        };
        assert!(s.set_open_menu(
            gen_bring,
            Menu {
                items: vec![MenuItem {
                    label: "Konsole".into(),
                    icon: None,
                    action: Some(Action::FocusWindow { id: "{k1}".into() }),
                    items: vec![],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                }],
            }
        ));
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation: gen_bring,
                outcome: MenuOutcome::Selected(vec![0]),
            }),
            vec![Effect::FocusWindow {
                id: "{k1}".into(),
                bring_to_mouse: true,
            }]
        );

        // Se o KWin não responder sem menu aberto: menu_unavailable limpa o estado sem CloseMenu.
        let eff2 = s.handle(DaemonEvent::LongStart(Forward));
        let gen2 = match eff2.as_slice() {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("esperava OpenWindowSwitcher, veio {other:?}"),
        };
        assert_eq!(s.menu_unavailable(gen2), Vec::<Effect>::new());
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            Vec::<Effect>::new()
        );

        // Se havia um menu Click já aberto na tela e a lista falha/vem vazia: emite CloseMenu.
        assert!(matches!(
            s.handle(DaemonEvent::Ctl(CtlCommand::OpenMenu)).as_slice(),
            [Effect::OpenMenu { held: false, .. }]
        ));
        assert!(s.menu_open());
        let gen3 = match s.handle(DaemonEvent::LongStart(Forward)).as_slice() {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("esperava OpenWindowSwitcher, veio {other:?}"),
        };
        assert_eq!(s.menu_unavailable(gen3), vec![Effect::CloseMenu]);
        assert!(!s.menu_open());

        // Ctrl+Tab (troca de aba) nunca usa o seletor radial: continua com SetWheelHold e HoldShortcut.
        let mut tab_cfg = cfg.clone();
        tab_cfg.buttons.forward = ButtonRole::Action {
            action: Action::Keys {
                combo: "Ctrl+Tab".into(),
            },
        };
        let tab_reload = s.apply_config(tab_cfg);
        assert!(tab_reload.contains(&Effect::SetWheelHold(Forward, true)));
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::HoldShortcut("Ctrl+Tab".into())]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseShortcut]
        );

        // Trocar para Padrão do KDE num reload liga SetWheelHold e volta ao Alt+Tab segurado.
        let mut kde_cfg = cfg.clone();
        kde_cfg.buttons.window_switcher.forward = WindowSwitcher::Kde;
        let _ = s.apply_config(kde_cfg);
        assert_eq!(
            s.handle(DaemonEvent::LongStart(Forward)),
            vec![Effect::HoldShortcut("Alt+Tab".into())]
        );
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseShortcut]
        );

        // Trocar para Miniaturas (P2) desliga SetWheelHold (a roda muda de página no overlay)
        // e emite OpenWindowSwitcher com WindowSwitcher::RadialThumbnails.
        let mut thumb_cfg = cfg;
        thumb_cfg.buttons.window_switcher.forward = WindowSwitcher::RadialThumbnails;
        let thumb_reload = s.apply_config(thumb_cfg);
        assert!(thumb_reload.contains(&Effect::SetWheelHold(Forward, false)));
        assert!(matches!(
            s.handle(DaemonEvent::LongStart(Forward)).as_slice(),
            [Effect::OpenWindowSwitcher {
                switcher: WindowSwitcher::RadialThumbnails,
                ..
            }]
        ));
    }

    // ----------------------------------------------------------------- controle (gamepad)

    #[test]
    fn pad_mouse_actions_work_with_the_radial_closed() {
        let mut state = State::new(Config::default()).0;
        let action = keys("ctrl+s");
        assert_eq!(
            state.handle(DaemonEvent::Pad(PadEvent::MouseAction(action.clone()))),
            [Effect::RunAction(action)]
        );
        assert_eq!(
            state.handle(DaemonEvent::RunAction(Action::PadMouse)),
            [Effect::RunAction(Action::PadMouse)]
        );
    }

    #[test]
    fn radial_selection_runs_the_pad_mouse_toggle_and_closes_the_pad_menu() {
        let mut config = Config::default();
        config.menu.items[0].action = Some(Action::PadMouse);
        let mut state = State::new(config).0;
        state.handle(pad(PadEvent::Open));
        assert_eq!(
            state.handle(outcome(&state, MenuOutcome::Selected(vec![0]))),
            [Effect::RunAction(Action::PadMouse), Effect::PadMenuClosed]
        );
    }

    fn pad(e: PadEvent) -> DaemonEvent {
        DaemonEvent::Pad(e)
    }

    /// Estado com o menu do controle aberto.
    fn pad_opened() -> State {
        let mut s = State::new(Config::default()).0;
        let eff = s.handle(pad(PadEvent::Open));
        assert!(
            matches!(eff.as_slice(), [Effect::OpenPadMenu { menu, theme: None, generation }]
                if *menu == Config::default().menu && *generation == s.menu_generation),
            "{eff:?}"
        );
        s
    }

    #[test]
    fn pad_switcher_opens_the_radial_switcher_in_the_style_of_the_mouse_one() {
        let mut s = State::new(Config::default()).0;
        let eff = s.handle(pad(PadEvent::SwitcherOpen));
        assert!(
            matches!(eff.as_slice(), [Effect::OpenWindowSwitcher {
                switcher: WindowSwitcher::Radial, theme: None, pad: true, generation }]
                if *generation == s.menu_generation),
            "{eff:?}"
        );
        // O controle guia o seletor como o menu.
        assert_eq!(s.handle(pad(PadEvent::Confirm)), vec![Effect::PadConfirm]);
        // O desfecho libera o controle.
        assert_eq!(
            s.handle(outcome(&s, MenuOutcome::Cancelled)),
            vec![Effect::PadMenuClosed]
        );
        // Com o Alt+Tab do mouse em Miniaturas, o do controle também.
        let mut cfg = Config::default();
        cfg.buttons.window_switcher.back = WindowSwitcher::RadialThumbnails;
        let mut s = State::new(cfg).0;
        assert!(matches!(
            s.handle(pad(PadEvent::SwitcherOpen)).as_slice(),
            [Effect::OpenWindowSwitcher {
                switcher: WindowSwitcher::RadialThumbnails,
                pad: true,
                ..
            }]
        ));
    }

    #[test]
    fn pad_switcher_that_fails_to_open_frees_the_pad_and_a_menu_blocks_it() {
        let mut s = State::new(Config::default()).0;
        let generation = match s.handle(pad(PadEvent::SwitcherOpen)).as_slice() {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("{other:?}"),
        };
        assert_eq!(s.menu_unavailable(generation), vec![Effect::PadMenuClosed]);
        // Com um menu do mouse aberto, o controle espera.
        let mut s = State::new(Config::default()).0;
        s.handle(DaemonEvent::LongStart(SideButton::Back));
        assert_eq!(
            s.handle(pad(PadEvent::SwitcherOpen)),
            vec![Effect::PadMenuClosed]
        );
    }

    #[test]
    fn pad_open_uses_the_global_menu_and_routes_aim_release_confirm_cancel() {
        let mut s = pad_opened();
        assert_eq!(
            s.handle(pad(PadEvent::Aim {
                x: 0.0,
                y: -1.0,
                source: AimSource::Right
            })),
            vec![Effect::PadAim {
                x: 0.0,
                y: -1.0,
                source: AimSource::Right
            }]
        );
        assert_eq!(
            s.handle(pad(PadEvent::Right { x: 0.0, y: -1.0 })),
            vec![Effect::PadRight { x: 0.0, y: -1.0 }]
        );
        assert_eq!(
            s.handle(pad(PadEvent::Shortcut { code: 0x133 })),
            vec![Effect::PadShortcut { code: 0x133 }]
        );
        assert_eq!(
            s.handle(pad(PadEvent::Release)),
            vec![Effect::PadRelease { stay_open: false }]
        );
        assert_eq!(s.handle(pad(PadEvent::Confirm)), vec![Effect::PadConfirm]);
        assert_eq!(s.handle(pad(PadEvent::Cancel)), vec![Effect::PadCancel]);
    }

    #[test]
    fn pad_events_without_a_pad_menu_do_nothing() {
        let mut s = State::new(Config::default()).0;
        for e in [
            PadEvent::Aim {
                x: 1.0,
                y: 0.0,
                source: AimSource::Left,
            },
            PadEvent::Shortcut { code: 0x133 },
            PadEvent::Right { x: 1.0, y: 0.0 },
            PadEvent::Release,
            PadEvent::Confirm,
            PadEvent::Cancel,
        ] {
            assert_eq!(s.handle(pad(e.clone())), Vec::new(), "{e:?}");
        }
    }

    #[test]
    fn choosing_in_the_pad_menu_runs_the_action_and_frees_the_pad() {
        let c = Config {
            menu: Menu {
                items: vec![front_item()],
            },
            ..Config::default()
        };
        let mut s = State::new(c).0;
        s.handle(pad(PadEvent::Open));
        assert_eq!(
            s.handle(outcome(&s, MenuOutcome::Selected(vec![0]))),
            vec![Effect::RunAction(keys("alt+F4")), Effect::PadMenuClosed]
        );
        // Fechado: o analógico não faz mais nada.
        assert_eq!(
            s.handle(pad(PadEvent::Aim {
                x: 1.0,
                y: 0.0,
                source: AimSource::Left
            })),
            Vec::new()
        );
    }

    #[test]
    fn cancelling_the_pad_menu_frees_the_pad() {
        let mut s = pad_opened();
        assert_eq!(
            s.handle(outcome(&s, MenuOutcome::Cancelled)),
            vec![Effect::PadMenuClosed]
        );
        // Dá para abrir de novo.
        assert!(matches!(
            s.handle(pad(PadEvent::Open)).as_slice(),
            [Effect::OpenPadMenu { .. }]
        ));
    }

    #[test]
    fn an_item_that_keeps_the_menu_open_does_not_free_the_pad() {
        let mut s = pad_opened();
        let eff = s.handle(outcome(
            &s,
            MenuOutcome::Triggered {
                path: vec![0],
                action: None,
            },
        ));
        assert!(!eff.contains(&Effect::PadMenuClosed), "{eff:?}");
        assert_eq!(
            s.handle(pad(PadEvent::Release)),
            vec![Effect::PadRelease { stay_open: false }]
        );
    }

    #[test]
    fn pad_open_is_refused_while_paused_locked_or_another_menu_is_open() {
        let mut s = State::new(Config::default()).0;
        s.handle(ctl(CtlCommand::Pause));
        assert_eq!(s.handle(pad(PadEvent::Open)), vec![Effect::PadMenuClosed]);
        s.handle(ctl(CtlCommand::Resume));
        // Menu do mouse aberto: o controle espera, sem mexer nele.
        s.handle(DaemonEvent::LongStart(Back));
        assert_eq!(s.handle(pad(PadEvent::Open)), vec![Effect::PadMenuClosed]);
        assert_eq!(s.handle(pad(PadEvent::Release)), Vec::new());
        // Sessão bloqueada.
        let mut s = State::new(Config::default()).0;
        s.handle(DaemonEvent::SessionLocked);
        assert_eq!(s.handle(pad(PadEvent::Open)), vec![Effect::PadMenuClosed]);
    }

    #[test]
    fn pad_open_respects_the_game_and_fullscreen_blocks() {
        let mut c = Config::default();
        c.input.disable_in_fullscreen = true;
        let mut s = State::new(c).0;
        s.handle(window("jogo", true));
        assert_eq!(s.handle(pad(PadEvent::Open)), vec![Effect::PadMenuClosed]);
    }

    #[test]
    fn a_mouse_menu_replacing_the_pad_menu_frees_the_pad() {
        let mut s = pad_opened();
        let eff = s.handle(DaemonEvent::LongStart(Back));
        assert!(eff.contains(&Effect::PadMenuClosed), "{eff:?}");
        // O controle não guia mais o menu do mouse.
        assert_eq!(
            s.handle(pad(PadEvent::Aim {
                x: 1.0,
                y: 0.0,
                source: AimSource::Left
            })),
            Vec::new()
        );
        assert_eq!(s.handle(pad(PadEvent::Release)), Vec::new());
    }

    #[test]
    fn pad_abort_closes_the_menu_even_inside_a_drawer() {
        let mut s = pad_opened();
        assert_eq!(s.handle(pad(PadEvent::Abort)), vec![Effect::CloseMenu]);
        // Sem menu do controle, não há o que fechar.
        let mut s = State::new(Config::default()).0;
        assert_eq!(s.handle(pad(PadEvent::Abort)), Vec::new());
    }

    #[test]
    fn menu_unavailable_frees_the_pad() {
        let mut s = pad_opened();
        let eff = s.menu_unavailable(s.menu_generation);
        assert!(eff.contains(&Effect::PadMenuClosed), "{eff:?}");
    }

    #[test]
    fn quit_closes_the_pad_menu_and_frees_the_pad() {
        let mut s = pad_opened();
        let eff = s.handle(ctl(CtlCommand::Quit));
        assert!(eff.contains(&Effect::CloseMenu));
        assert!(eff.contains(&Effect::PadMenuClosed), "{eff:?}");
    }

    fn window_leaf(id: &str) -> MenuItem {
        MenuItem {
            label: "Janela".into(),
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

    #[test]
    fn closing_a_window_in_the_switcher_keeps_it_open_for_the_mouse_and_the_pad() {
        let mut cfg = Config::default();
        cfg.buttons.forward = ButtonRole::Action {
            action: Action::Keys {
                combo: "Alt+Tab".into(),
            },
        };
        cfg.buttons.window_switcher.forward = WindowSwitcher::RadialThumbnails;
        let (mut s, _) = State::new(cfg);
        let generation = match s.handle(DaemonEvent::LongStart(Forward)).as_slice() {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("{other:?}"),
        };
        let mut drawer = window_leaf("app");
        drawer.action = None;
        drawer.items = vec![window_leaf("{w2}"), window_leaf("{w3}")];
        assert!(s.set_open_menu(
            generation,
            Menu {
                items: vec![window_leaf("{w1}"), drawer],
            }
        ));
        // Botão direito sobre um cartão: fecha pelo id interno, com o estilo do seletor aberto.
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::CloseWindow(vec![1, 1]),
            }),
            vec![Effect::CloseWindow {
                id: "{w3}".into(),
                generation,
                switcher: WindowSwitcher::RadialThumbnails,
            }]
        );
        // O seletor segue aberto: o botão segurado continua sendo dele.
        assert!(s.menu_open());
        assert_eq!(
            s.handle(DaemonEvent::LongEnd(Forward)),
            vec![Effect::ReleaseHeldMenu]
        );
        // Caminho que não é uma janela (a gaveta do app) ou inválido: nada.
        for path in [vec![1], vec![7]] {
            assert!(
                s.handle(DaemonEvent::Menu {
                    generation,
                    outcome: MenuOutcome::CloseWindow(path),
                })
                .is_empty()
            );
        }
        // Pedido de um seletor já substituído: descartado.
        assert!(
            s.handle(DaemonEvent::Menu {
                generation: generation.wrapping_sub(1),
                outcome: MenuOutcome::CloseWindow(vec![0]),
            })
            .is_empty()
        );

        // Pelo controle: fechar não libera o controle (o seletor segue aberto).
        let mut s = State::new(Config::default()).0;
        let generation = match s.handle(pad(PadEvent::SwitcherOpen)).as_slice() {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("{other:?}"),
        };
        assert!(s.set_open_menu(
            generation,
            Menu {
                items: vec![window_leaf("{p1}")],
            }
        ));
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::CloseWindow(vec![0]),
            }),
            vec![Effect::CloseWindow {
                id: "{p1}".into(),
                generation,
                switcher: WindowSwitcher::Radial,
            }]
        );
        // A lista nova ganha outra geração; o controle continua guiando o seletor.
        let renewed = s
            .renew_switcher(
                generation,
                Menu {
                    items: vec![window_leaf("{p2}")],
                },
            )
            .expect("seletor aberto");
        assert_ne!(renewed, generation);
        assert_eq!(s.handle(pad(PadEvent::Cancel)), vec![Effect::PadCancel]);
        // Geração velha ou menu fechado: nada a renovar.
        assert_eq!(s.renew_switcher(generation, Menu { items: vec![] }), None);
        // O seletor fecha com `Cancelled` e o controle é liberado.
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation: renewed,
                outcome: MenuOutcome::Cancelled,
            }),
            vec![Effect::PadMenuClosed]
        );
        assert!(!s.menu_open());
        assert_eq!(
            s.renew_switcher(renewed, Menu { items: vec![] }),
            None,
            "fechado"
        );
    }

    /// Seletor de miniaturas aberto pelo botão lateral, com as janelas `ids`.
    fn thumbnails_open(ids: &[&str]) -> (State, u64) {
        let mut cfg = Config::default();
        cfg.buttons.forward = ButtonRole::Action {
            action: Action::Keys {
                combo: "Alt+Tab".into(),
            },
        };
        cfg.buttons.window_switcher.forward = WindowSwitcher::RadialThumbnails;
        let (mut s, _) = State::new(cfg);
        let generation = match s.handle(DaemonEvent::LongStart(Forward)).as_slice() {
            [Effect::OpenWindowSwitcher { generation, .. }] => *generation,
            other => panic!("{other:?}"),
        };
        assert!(s.set_open_menu(
            generation,
            Menu {
                items: ids.iter().map(|id| window_leaf(id)).collect(),
            }
        ));
        (s, generation)
    }

    #[test]
    fn a_second_close_on_the_old_list_is_dropped_after_the_new_list() {
        let (mut s, generation) = thumbnails_open(&["{w1}", "{w2}", "{w3}"]);
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::CloseWindow(vec![1]),
            }),
            vec![Effect::CloseWindow {
                id: "{w2}".into(),
                generation,
                switcher: WindowSwitcher::RadialThumbnails,
            }]
        );
        let renewed = s
            .renew_switcher(
                generation,
                Menu {
                    items: vec![window_leaf("{w1}"), window_leaf("{w3}")],
                },
            )
            .expect("seletor aberto");
        // Botão direito duplo: o segundo saiu da lista velha (índice 1, que era a w2) e não
        // pode fechar a janela que agora ocupa o índice 1 (a w3).
        assert!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::CloseWindow(vec![1]),
            })
            .is_empty()
        );
        assert!(s.menu_open());
        // Na lista nova, o índice 1 é a w3.
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation: renewed,
                outcome: MenuOutcome::CloseWindow(vec![1]),
            }),
            vec![Effect::CloseWindow {
                id: "{w3}".into(),
                generation: renewed,
                switcher: WindowSwitcher::RadialThumbnails,
            }]
        );
    }

    #[test]
    fn a_choice_on_the_old_list_focuses_the_same_window_in_the_new_one() {
        let (mut s, generation) = thumbnails_open(&["{w1}", "{w2}", "{w3}"]);
        s.handle(DaemonEvent::Menu {
            generation,
            outcome: MenuOutcome::CloseWindow(vec![1]),
        });
        let renewed = s
            .renew_switcher(
                generation,
                Menu {
                    items: vec![window_leaf("{w1}"), window_leaf("{w3}")],
                },
            )
            .expect("seletor aberto");
        // Soltou o botão sobre a w3 antes de a lista nova chegar ao overlay (índice 2 da
        // velha): foca a w3, pelo id, e o seletor fecha.
        assert_eq!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Selected(vec![2]),
            }),
            vec![Effect::FocusWindow {
                id: "{w3}".into(),
                bring_to_mouse: false
            }]
        );
        assert!(!s.menu_open());
        // O `Cancelled` que o overlay manda na geração nova (ele já tinha fechado) não faz nada,
        // e o botão segurado já não é do menu.
        assert!(
            s.handle(DaemonEvent::Menu {
                generation: renewed,
                outcome: MenuOutcome::Cancelled,
            })
            .is_empty()
        );
        assert!(s.handle(DaemonEvent::LongEnd(Forward)).is_empty());

        // Soltou sobre a janela que acabou de fechar: nada é focado; o `Cancelled` fecha.
        let (mut s, generation) = thumbnails_open(&["{w1}", "{w2}"]);
        let renewed = s
            .renew_switcher(
                generation,
                Menu {
                    items: vec![window_leaf("{w1}")],
                },
            )
            .expect("seletor aberto");
        assert!(
            s.handle(DaemonEvent::Menu {
                generation,
                outcome: MenuOutcome::Selected(vec![1]),
            })
            .is_empty()
        );
        s.handle(DaemonEvent::Menu {
            generation: renewed,
            outcome: MenuOutcome::Cancelled,
        });
        assert!(!s.menu_open());
        // Uma escolha de um menu substituído de verdade (não renovado) continua descartada.
        let (mut s, generation) = thumbnails_open(&["{w1}", "{w2}"]);
        assert!(
            s.handle(DaemonEvent::Menu {
                generation: generation.wrapping_sub(1),
                outcome: MenuOutcome::Selected(vec![0]),
            })
            .is_empty()
        );
        assert!(s.menu_open());
    }
}
