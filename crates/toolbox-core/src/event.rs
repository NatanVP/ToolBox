//! Mensagens trocadas entre as threads do daemon.
//!
//! Cada integração (input, overlay, KWin, IPC) roda na própria thread e envia
//! [`DaemonEvent`] por um `std::sync::mpsc::Sender` ao laço principal.

use crate::action::{Action, DictationMode};

/// Botões laterais tratados com clique curto/longo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SideButton {
    /// `BTN_SIDE` no Linux; "voltar".
    Back,
    /// `BTN_EXTRA` no Linux; "avançar".
    Forward,
}

/// Resultado de uma interação com o menu radial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuOutcome {
    /// Caminho de índices até o item escolhido (`[2]` = 3º item da raiz,
    /// `[2, 0]` = 1º item do submenu do 3º item). Fecha o menu.
    Selected(Vec<usize>),
    /// Item acionado mantendo o menu aberto (ex.: volume repetido por clique, tecla ou roda).
    /// `action` sobrepõe a ação do item em `path` quando a roda gira na direção oposta.
    Triggered {
        path: Vec<usize>,
        action: Option<crate::action::Action>,
    },
    /// Seletor de janelas: pede para fechar a janela do item em `path` (botão direito sobre o
    /// cartão ou item, ou `X` do controle). O seletor continua aberto até a lista nova chegar.
    CloseWindow(Vec<usize>),
    Cancelled,
}

/// De onde vem a direção do controle: define o que ela faz no menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AimSource {
    /// Analógico esquerdo: só destaca; `A` ativa.
    Left,
    /// Analógico direito: destaca e ativa assim que a fatia se firma (ver `PadEvent::Right`).
    Right,
    /// D-pad: só destaca; `A` ativa.
    Dpad,
}

/// Gestos do menu radial e ações do modo mouse vindos da thread do controle.
#[derive(Debug, Clone, PartialEq)]
pub enum PadEvent {
    /// O botão-gatilho foi segurado pelo tempo de segurar: abre o menu.
    Open,
    /// O botão do Alt+Tab (`[gamepad] switcher`) foi segurado pelo tempo de segurar: abre o
    /// seletor de janelas radial, guiado como o menu (`Aim`, `Right`, `Release`, `Confirm`…).
    SwitcherOpen,
    /// Direção do analógico ou do D-pad (`x` para a direita, `y` para baixo, como na tela).
    /// `(0, 0)` = dentro da zona morta; o módulo chega a 1 com o analógico todo empurrado.
    /// `source` diz qual controle apontou (`(0, 0)` vem com a última origem conhecida).
    Aim { x: f32, y: f32, source: AimSource },
    /// Analógico **direito** sozinho, com a zona morta dele (`(0, 0)` = dentro dela). Sai também
    /// ao abrir o menu. O overlay estabiliza a fatia apontada e ativa o item (ver `Aim`), e
    /// rearma quando o analógico volta ao centro, mesmo que o esquerdo ou o D-pad vença a mira.
    Right { x: f32, y: f32 },
    /// O gatilho foi solto: o overlay decide pela seleção real (centro cancela, a menos que o
    /// menu deva ficar aberto).
    Release,
    /// `A`: confirma o item apontado.
    Confirm,
    /// `B`: volta uma gaveta ou cancela.
    Cancel,
    /// Botão de atalho (`BTN_NORTH`, `BTN_TL`…; gatilho analógico passado da metade conta):
    /// escolhe o item da gaveta atual que tem esse botão em `pad_button`.
    Shortcut { code: u16 },
    /// Fecha o menu do controle à força, mesmo dentro de uma gaveta: o controle sumiu ou o
    /// prazo de segurança venceu, e ninguém mais poderá guiar o menu.
    Abort,
    /// Ação de um botão no modo mouse, com o menu radial fechado.
    MouseAction(Action),
}

/// Janela ativa informada pela plataforma (KWin no Linux).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowInfo {
    /// `resourceClass` no KWin (ex.: `firefox`, `org.kde.konsole`).
    pub app_id: String,
    pub pid: Option<u32>,
    /// Identificador único da janela na sessão do compositor (`internalId` no KWin).
    pub window_id: Option<String>,
    pub fullscreen: bool,
    /// Nome da saída (ex.: `DP-1`).
    pub output: Option<String>,
}

/// Comandos recebidos pela IPC local (`toolboxd ctl ...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtlCommand {
    /// Desliga os gestos: os botões laterais passam direto.
    Pause,
    Resume,
    Toggle,
    /// Abre o menu radial sob o cursor, sem botão.
    OpenMenu,
    ReloadConfig,
    Quit,
    /// Inicia o ditado pelo mesmo caminho do gesto; `None` = `dictation.default_mode`.
    Dictate(Option<DictationMode>),
    /// Para o ditado começado por [`CtlCommand::Dictate`], com o mesmo modo.
    DictateStop,
    /// Cancela o ditado (e a reescrita em andamento), venha de onde vier.
    DictateCancel,
    /// Inicia com o modo padrão ou para o ditado começado pelo ctl (item "Ditado" da bandeja).
    DictateToggle,
    /// Limpa o histórico de clipboard inteiro (favoritos inclusive), na memória e no disco.
    ClipClear,
    /// Abre a janela do histórico de clipboard (mesmo caminho da ação `clipboard_history`).
    ClipHistory,
    /// Refaz a última ação repetível (mesmo caminho da ação `repeat`).
    Repeat,
    /// "Testar na tela" das configurações: abre o menu real com o tema em edição por alguns
    /// segundos, sem executar ações. A IPC lê e valida o tema antes de aceitar o pedido e
    /// entrega ao laço um [`DaemonEvent::ThemeTest`]; este comando nunca chega ao laço sozinho.
    TestTheme,
}

/// Evento entregue ao laço principal do daemon.
#[derive(Debug, Clone, PartialEq)]
pub enum DaemonEvent {
    /// O limiar foi atingido com o botão ainda pressionado.
    LongStart(SideButton),
    /// O botão foi solto depois de um `LongStart`.
    LongEnd(SideButton),
    /// Roda do mouse girada com um botão de atalho segurado (a captura a engole): `steps > 0` é
    /// para cima, `steps < 0` para baixo.
    Wheel {
        button: SideButton,
        steps: i32,
    },
    /// Clique curto retido pela captura (ditado em modo alternância gravando): o botão original
    /// não chegou ao app. O laço conclui o ditado ou, se ele já acabou, pede o reenvio do clique.
    CapturedClick(SideButton),
    /// Desfecho do menu aberto com a geração `generation` (o número que o laço mandou na
    /// abertura). Um menu novo cancela o aberto: pela geração, o laço reconhece o desfecho
    /// atrasado do menu substituído e o ignora.
    Menu {
        generation: u64,
        outcome: MenuOutcome,
    },
    /// A sessão gráfica atual foi bloqueada ou vai bloquear.
    SessionLocked,
    /// A sessão gráfica atual foi desbloqueada.
    SessionUnlocked,
    /// O logind anunciou a preparação para suspensão.
    Sleeping,
    /// O logind anunciou o retorno da suspensão.
    Woke,
    ActiveWindow(WindowInfo),
    /// Gesto do controle ([`PadEvent`]).
    Pad(PadEvent),
    Ctl(CtlCommand),
    /// Item do menu escolhido fora do menu radial (busca do KRunner): segue o mesmo caminho
    /// de uma escolha no menu.
    RunAction(crate::action::Action),
    /// Item do menu escolhido pela busca do KRunner, com o tema do nível em que ele está (o do
    /// item, senão o da gaveta, senão o geral): a janela que ele abrir fica nesse tema, como
    /// pelo menu radial.
    RunMenuAction {
        action: crate::action::Action,
        theme: String,
    },
    /// Tema em edição já lido e validado pela IPC ([`CtlCommand::TestTheme`]): o laço abre o
    /// menu real com ele, sem executar ações. As preferências globais em edição, se vieram,
    /// valem só para esse menu ([`crate::config::MotionPreferences`]).
    ThemeTest(
        Box<crate::theme::Theme>,
        Option<crate::config::MotionPreferences>,
    ),
    /// Resultado de cada `StartDictation` na thread de trabalho, na ordem em que foram pedidos:
    /// `recording = false` se o ditado não começou (recusado durante uma reescrita, falha do
    /// Handy). O laço usa isso para não ficar achando que há ditado em andamento.
    DictationStart {
        recording: bool,
    },
    /// Uma integração falhou de forma irrecuperável (ex.: mouse desconectado).
    IntegrationError {
        source: &'static str,
        message: String,
    },
}
