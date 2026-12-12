//! Ações executáveis a partir do menu radial ou de um botão.

use serde::{Deserialize, Serialize};

use crate::transform::TransformOp;

/// Maior id de modo de ditado, em bytes.
pub const MODE_ID_MAX: usize = 32;

/// Id do modo pronto "Editar por voz": a fala vira a instrução sobre o texto selecionado.
pub const VOICE_EDIT_MODE_ID: &str = "editar";

/// Id de um modo de ditado (`corrigido`, `topicos`, ou um definido pelo usuário):
/// 1–32 caracteres `[a-z0-9_-]`, guardado inline para o modo continuar `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModeId {
    len: u8,
    bytes: [u8; MODE_ID_MAX],
}

impl ModeId {
    /// `None` se vazio, longo demais ou com caracteres fora de `[a-z0-9_-]`.
    pub fn new(id: &str) -> Option<Self> {
        let valid = !id.is_empty()
            && id.len() <= MODE_ID_MAX
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
        if !valid {
            return None;
        }
        let mut bytes = [0; MODE_ID_MAX];
        bytes[..id.len()].copy_from_slice(id.as_bytes());
        Some(Self {
            len: id.len() as u8,
            bytes,
        })
    }

    pub fn as_str(&self) -> &str {
        // Só ASCII entra em `new`, então a conversão nunca falha.
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl std::fmt::Debug for ModeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ModeId({:?})", self.as_str())
    }
}

impl std::fmt::Display for ModeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Modo de ditado. Em TOML é um id de modo: `"raw"` (ids antigos `"plain"` e `"normal"`) é o
/// texto do Handy sem IA, `"post_process"` continua valendo e qualquer outro id é um modo do
/// ToolBox (`docs/research/11-modos-de-ditado.md`), reescrito pelo hook do Handy. Ids antigos
/// viram o atual na leitura ([`canonical_mode_id`]): `corrigido` é `natural`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum DictationMode {
    /// `handy --toggle-transcription`, texto sem reescrita.
    #[default]
    Plain,
    /// `handy --toggle-post-process` (pós-processamento do próprio Handy).
    PostProcess,
    /// Modo do ToolBox: `--toggle-transcription` + reescrita no hook.
    Mode(ModeId),
}

impl DictationMode {
    /// Modo pronto "Editar por voz" (`editar`).
    pub fn voice_edit() -> Self {
        // `VOICE_EDIT_MODE_ID` é constante válida (`[a-z]`, curta); o `Plain` nunca é alcançado.
        ModeId::new(VOICE_EDIT_MODE_ID).map_or(DictationMode::Plain, DictationMode::Mode)
    }

    /// Este modo é o "Editar por voz" (`editar`)?
    pub fn is_voice_edit(self) -> bool {
        self.id() == VOICE_EDIT_MODE_ID
    }

    /// Id canônico do modo (`Plain` é `raw`).
    pub fn id(&self) -> &str {
        match self {
            DictationMode::Plain => "raw",
            DictationMode::PostProcess => "post_process",
            DictationMode::Mode(id) => id.as_str(),
        }
    }

    pub fn parse(id: &str) -> Result<Self, String> {
        match canonical_mode_id(id) {
            "raw" | "plain" | "normal" => Ok(DictationMode::Plain),
            "post_process" => Ok(DictationMode::PostProcess),
            other => ModeId::new(other).map(DictationMode::Mode).ok_or_else(|| {
                format!(
                    "modo de ditado `{other}` inválido: use 1–{MODE_ID_MAX} caracteres [a-z0-9_-]"
                )
            }),
        }
    }
}

/// Id atual de um id antigo de modo (`corrigido` → `natural`); os outros voltam iguais.
/// `plain` e `normal` (o `raw`) são tratados em [`DictationMode::parse`].
pub fn canonical_mode_id(id: &str) -> &str {
    match id {
        "corrigido" => "natural",
        other => other,
    }
}

impl TryFrom<String> for DictationMode {
    type Error = String;
    fn try_from(id: String) -> Result<Self, String> {
        DictationMode::parse(&id)
    }
}

impl From<DictationMode> for String {
    fn from(mode: DictationMode) -> String {
        match mode {
            // Mantém a grafia antiga para não reescrever configs existentes.
            DictationMode::Plain => "plain".into(),
            other => other.id().into(),
        }
    }
}

/// Formato de cor copiado pelo conta-gotas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorFormat {
    #[default]
    Hex,
    Rgb,
    Hsl,
}
fn capture_region_default() -> bool {
    true
}
fn ocr_language_default() -> String {
    "auto".into()
}

/// Idioma do OCR: `auto` ou códigos do Tesseract unidos por `+` (ex.: `por+eng`). Só letras,
/// `_` e `+`: vira argumento do Tesseract, nunca começa com `-`.
pub fn valid_ocr_language(language: &str) -> bool {
    !language.is_empty()
        && language.len() <= 64
        && language
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'+'))
}

/// Uma ação. Serializada em TOML com a chave `type`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Executa um programa sem shell. `command[0]` é o executável.
    Launch { command: Vec<String> },
    /// Abre uma URL `http(s)` no navegador padrão.
    OpenUrl { url: String },
    /// Abre uma pasta ou arquivo no aplicativo padrão.
    OpenPath { path: String },
    /// Envia uma combinação de teclas pelo teclado virtual (ex.: `ctrl+c`).
    Keys { combo: String },
    /// Alterna o ditado do Handy.
    Dictation {
        #[serde(default)]
        mode: DictationMode,
    },
    /// `handy --cancel`
    DictationCancel,
    /// Abre a janela do histórico de clipboard na saída do cursor.
    ClipboardHistory,
    /// Leva 3: cola o próximo item da sequência marcada no histórico.
    PasteNext,

    // ---- Fase 3, Task 1: IA no texto selecionado ----
    /// IA no texto selecionado: lê a seleção, reescreve com `op` e cola o resultado no lugar.
    /// `instruction` só vale (e é obrigatória) em `op = "custom"`.
    TextAi {
        op: TextAiOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instruction: Option<String>,
    },
    // ---- fim da Task 1 ----
    /// "Pedir à IA": pega o texto selecionado (ou o do clipboard), pergunta o que fazer com ele
    /// num cartão e deixa o resultado na área de transferência.
    AskAi,
    // --- Fase 3, Task 2: ferramentas de texto e desenvolvimento sem IA ---
    /// Transforma o texto selecionado ([`crate::transform`]). As operações sem entrada (UUID,
    /// senha, hora atual) colam o resultado no cursor; `count` só mostra um aviso; `qr_code`
    /// põe uma imagem PNG no clipboard.
    Transform {
        op: TransformOp,
        /// Comprimento da senha (`op = "password"`); padrão em
        /// [`crate::transform::PASSWORD_DEFAULT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<u32>,
    },
    // --- fim da Task 2 ---
    // Task 4 — ferramentas de arquivos; mantidas juntas para integração das worktrees.
    /// Transforma imagens copiadas no Dolphin; saída em arquivo novo.
    ImageTool {
        op: crate::files::ImageOp,
        #[serde(default)]
        format: Option<crate::files::ImageFormat>,
        #[serde(default)]
        quality: Option<u8>,
        #[serde(default)]
        max_width: Option<u32>,
        #[serde(default)]
        percent: Option<u16>,
    },
    /// Junta, divide ou gira PDFs copiados no Dolphin, sem sobrescrever.
    PdfTool { op: crate::files::PdfOp },
    // Task 3 — captura pelo portal; sem alterar as variantes dos outros agentes.
    Screenshot {
        #[serde(default = "capture_region_default")]
        region: bool,
        #[serde(default)]
        directory: Option<String>,
    },
    PickColor {
        #[serde(default)]
        format: ColorFormat,
    },
    Ocr {
        /// Consentimento específico para enviar pixels, independente do aceite do ditado.
        #[serde(default)]
        cloud_consent: bool,
        #[serde(default = "ocr_language_default")]
        language: String,
        #[serde(default)]
        model: Option<String>,
    },
    // Estúdio, Leva 1 (Task 3).
    /// Abre o Estúdio com o texto selecionado, numa categoria, num conjunto ou numa receita.
    /// `tool` fixa a ferramenta inicial (`"dev.codec"` ou `"text.case#camel"`); sem ela, vale
    /// a última usada.
    Studio {
        #[serde(default)]
        open: StudioOpen,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
    },
    // Leva 1, Task 3.
    /// Refaz a última ação repetível ([`Action::repeatable`]), lembrada só em memória.
    Repeat,
    /// Alterna o uso manual do controle como mouse.
    PadMouse,
    // Leva 1, Task 4 — frases prontas.
    /// Abre a lista de frases.
    Snippets,
    /// Cola direto a frase `name` (pergunta antes, se ela tiver `{perguntar:…}`).
    Snippet { name: String },
    // Leva 2, Task 3 — Colar como… e Controle de mídia.
    /// Cola o texto do clipboard convertido para `format`, restaurando o clipboard anterior.
    PasteAs { format: PasteFormat },
    /// Controla mídia via MPRIS (e volume do sistema ou do player).
    Media { op: MediaOp },
    // Leva 3, Task 3 — Fixar na tela.
    /// Recorta uma região da tela e a fixa como imagem flutuante sempre por cima.
    PinRegion,
    // Leva 3b, Task 12 — Seletor de janelas radial.
    /// Foca uma janela pelo id interno do compositor (montada na hora pelo seletor radial).
    FocusWindow { id: String },
    // Leva 4, Task 2 — Perguntar sobre a tela.
    /// Recorta uma região da tela e abre o cartão de perguntas à IA sobre o recorte. Sem
    /// interruptor: a imagem só sai depois que a pessoa escolhe uma opção no cartão, e isso já
    /// é o aceite de cada uso (o consentimento geral do provedor continua valendo).
    AskScreen,
}

/// Qual seletor de janelas um botão em modo Atalho (com combo de trocar janela, como `Alt+Tab`
/// ou `Meta+Tab`) abre ao segurar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowSwitcher {
    /// Padrão do KDE: segura o modificador e repete Tab pela roda do mouse.
    #[default]
    Kde,
    /// Radial do ToolBox (jeito A): roda de apps no cursor; empurrar para fora abre as janelas.
    Radial,
    /// Radial do ToolBox com cartões de miniaturas, por ordem de uso.
    RadialThumbnails,
}

impl WindowSwitcher {
    pub fn is_default(&self) -> bool {
        *self == Self::Kde
    }

    pub fn is_radial(self) -> bool {
        self != Self::Kde
    }

    pub fn id(self) -> &'static str {
        match self {
            WindowSwitcher::Kde => "kde",
            WindowSwitcher::Radial => "radial",
            WindowSwitcher::RadialThumbnails => "radial_thumbnails",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WindowSwitcher::Kde => "Padrão do KDE",
            WindowSwitcher::Radial | WindowSwitcher::RadialThumbnails => "Radial do ToolBox",
        }
    }
}

/// Maior id interno de janela aceito em [`Action::FocusWindow`].
pub const WINDOW_ID_MAX: usize = 256;

/// Formato da ação `paste_as` ("Colar como…"). Em TOML, `snake_case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteFormat {
    /// Texto sem formatação (apenas `text/plain`).
    PlainText,
    /// Junta linhas com espaço e colapsa espaços repetidos.
    OneLine,
    /// Remove parâmetros de rastreio (`utm_*`, `fbclid`, `gclid`, `mc_*`, `ref`) de uma URL.
    CleanUrl,
    /// Prefixa cada linha com `> `.
    Quote,
    /// Converte colunas separadas por tab, `;` ou `,` em tabela Markdown.
    MarkdownTable,
}

impl PasteFormat {
    pub const ALL: [PasteFormat; 5] = [
        PasteFormat::PlainText,
        PasteFormat::OneLine,
        PasteFormat::CleanUrl,
        PasteFormat::Quote,
        PasteFormat::MarkdownTable,
    ];

    /// Os formatos oferecidos no catálogo. O "Link limpo" (`clean_url`) saiu a pedido do
    /// usuário em 2026-12-08; configs antigas com ele continuam válidas.
    pub const OFFERED: [PasteFormat; 4] = [
        PasteFormat::PlainText,
        PasteFormat::OneLine,
        PasteFormat::Quote,
        PasteFormat::MarkdownTable,
    ];

    /// Id em TOML (o mesmo do serde).
    pub fn id(self) -> &'static str {
        match self {
            PasteFormat::PlainText => "plain_text",
            PasteFormat::OneLine => "one_line",
            PasteFormat::CleanUrl => "clean_url",
            PasteFormat::Quote => "quote",
            PasteFormat::MarkdownTable => "markdown_table",
        }
    }

    /// Nome curto em português.
    pub fn label(self) -> &'static str {
        match self {
            PasteFormat::PlainText => "Texto puro",
            PasteFormat::OneLine => "Uma linha",
            PasteFormat::CleanUrl => "Link limpo",
            PasteFormat::Quote => "Citação",
            PasteFormat::MarkdownTable => "Tabela Markdown",
        }
    }
}

/// Operação da ação `media` (controle de mídia). Em TOML, `snake_case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaOp {
    PlayPause,
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
}

impl MediaOp {
    pub const ALL: [MediaOp; 5] = [
        MediaOp::PlayPause,
        MediaOp::Next,
        MediaOp::Previous,
        MediaOp::VolumeUp,
        MediaOp::VolumeDown,
    ];

    /// Id em TOML (o mesmo do serde).
    pub fn id(self) -> &'static str {
        match self {
            MediaOp::PlayPause => "play_pause",
            MediaOp::Next => "next",
            MediaOp::Previous => "previous",
            MediaOp::VolumeUp => "volume_up",
            MediaOp::VolumeDown => "volume_down",
        }
    }

    /// Nome curto em português.
    pub fn label(self) -> &'static str {
        match self {
            MediaOp::PlayPause => "Tocar ou pausar",
            MediaOp::Next => "Próxima faixa",
            MediaOp::Previous => "Faixa anterior",
            MediaOp::VolumeUp => "Aumentar volume",
            MediaOp::VolumeDown => "Diminuir volume",
        }
    }

    /// `true` para ajustes de volume, que podem ser repetidos no próprio menu sem fechá-lo.
    pub fn is_volume(self) -> bool {
        matches!(self, MediaOp::VolumeUp | MediaOp::VolumeDown)
    }
}

/// O que o Estúdio abre. Em TOML, `open = { kind = "category", category = "text" }`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioOpen {
    /// A última categoria, conjunto ou receita da janela.
    #[default]
    Last,
    Category {
        category: crate::studio::Category,
    },
    /// Um conjunto do `studio.toml`, pelo nome.
    Set {
        name: String,
    },
    /// Uma receita do `studio.toml`, pelo nome; a janela abre com ela aplicada.
    Recipe {
        name: String,
    },
}

/// Maior nome de conjunto ou receita numa ação, em bytes.
pub const STUDIO_NAME_MAX: usize = 128;

impl StudioOpen {
    /// Argumento `--open` do `toolbox-studio`: `last`, `category:text`, `set:<nome>` ou
    /// `recipe:<nome>`. O nome vai inteiro depois do primeiro `:`, sem escape.
    pub fn to_arg(&self) -> String {
        match self {
            StudioOpen::Last => "last".into(),
            StudioOpen::Category { category } => format!("category:{}", category.id()),
            StudioOpen::Set { name } => format!("set:{name}"),
            StudioOpen::Recipe { name } => format!("recipe:{name}"),
        }
    }

    /// O inverso de [`StudioOpen::to_arg`]; `None` se não reconhece ou o nome está vazio.
    pub fn from_arg(s: &str) -> Option<Self> {
        if s == "last" {
            return Some(StudioOpen::Last);
        }
        let (kind, rest) = s.split_once(':')?;
        match kind {
            "category" => crate::studio::Category::from_id(rest)
                .map(|category| StudioOpen::Category { category }),
            _ if rest.is_empty() => None,
            "set" => Some(StudioOpen::Set { name: rest.into() }),
            "recipe" => Some(StudioOpen::Recipe { name: rest.into() }),
            _ => None,
        }
    }
}

/// Validação de `studio`: a ferramenta inicial (e a variante) precisa existir, e o nome do
/// conjunto ou da receita não pode ser vazio, longo demais nem ter caracteres de controle
/// (vira argumento do `toolbox-studio`).
fn validate_studio(open: &StudioOpen, tool: Option<&str>) -> Result<(), String> {
    if let Some(id) = tool
        && crate::studio::config::ToolRef(id.into())
            .resolve()
            .is_none()
    {
        return Err(format!("studio: ferramenta `{id}` não existe"));
    }
    match open {
        StudioOpen::Set { name } | StudioOpen::Recipe { name } => {
            if name.trim().is_empty() {
                Err("studio: nome do conjunto ou da receita vazio".into())
            } else if name.len() > STUDIO_NAME_MAX || name.chars().any(char::is_control) {
                Err(format!(
                    "studio: nome do conjunto ou da receita com mais de {STUDIO_NAME_MAX} bytes ou com caracteres de controle"
                ))
            } else {
                Ok(())
            }
        }
        StudioOpen::Last | StudioOpen::Category { .. } => Ok(()),
    }
}

// ---- Fase 3, Task 1: IA no texto selecionado ----

/// Operação de IA sobre o texto selecionado (ação `text_ai`). Em TOML, `snake_case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAiOp {
    /// Ortografia, acentos, gramática e pontuação, sem reescrever.
    Corrigir,
    /// pt→en ou en→pt, pelo idioma detectado no texto.
    Traduzir,
    /// Sempre para o inglês.
    TraduzirEn,
    /// Sempre para o português do Brasil.
    TraduzirPt,
    Resumir,
    Formal,
    Informal,
    MaisCurto,
    /// Instrução própria, em `instruction`.
    Custom,
}

impl TextAiOp {
    /// Id em TOML (o mesmo do serde).
    pub fn id(self) -> &'static str {
        match self {
            TextAiOp::Corrigir => "corrigir",
            TextAiOp::Traduzir => "traduzir",
            TextAiOp::TraduzirEn => "traduzir_en",
            TextAiOp::TraduzirPt => "traduzir_pt",
            TextAiOp::Resumir => "resumir",
            TextAiOp::Formal => "formal",
            TextAiOp::Informal => "informal",
            TextAiOp::MaisCurto => "mais_curto",
            TextAiOp::Custom => "custom",
        }
    }

    /// Nome curto para avisos da bandeja (nunca leva o texto).
    pub fn label(self) -> &'static str {
        match self {
            TextAiOp::Corrigir => "Corrigir",
            TextAiOp::Traduzir => "Traduzir",
            TextAiOp::TraduzirEn => "Traduzir para o inglês",
            TextAiOp::TraduzirPt => "Traduzir para o português",
            TextAiOp::Resumir => "Resumir",
            TextAiOp::Formal => "Formal",
            TextAiOp::Informal => "Informal",
            TextAiOp::MaisCurto => "Mais curto",
            TextAiOp::Custom => "Instrução própria",
        }
    }
}

/// Validação de `text_ai`: `custom` exige `instruction` (até
/// [`crate::rewrite::MAX_INSTRUCTION_BYTES`]); as outras ops a recusam, para não ser ignorada
/// em silêncio.
fn validate_text_ai(op: TextAiOp, instruction: Option<&str>) -> Result<(), String> {
    match (op, instruction) {
        (TextAiOp::Custom, Some(i)) if i.trim().is_empty() => {
            Err("text_ai: `instruction` vazia".into())
        }
        (TextAiOp::Custom, Some(i)) if i.len() > crate::rewrite::MAX_INSTRUCTION_BYTES => {
            Err(format!(
                "text_ai: `instruction` acima de {} bytes",
                crate::rewrite::MAX_INSTRUCTION_BYTES
            ))
        }
        (TextAiOp::Custom, Some(_)) => Ok(()),
        (TextAiOp::Custom, None) => Err("text_ai: op = \"custom\" precisa de `instruction`".into()),
        (op, Some(_)) => Err(format!(
            "text_ai: `instruction` só vale com op = \"custom\" (op = \"{}\")",
            op.id()
        )),
        (_, None) => Ok(()),
    }
}

// ---- fim da Task 1 ----

impl Action {
    /// Vale como "última ação" para [`Action::Repeat`]: qualquer uma, menos o próprio e foco de
    /// janela efêmera.
    pub fn repeatable(&self) -> bool {
        !matches!(
            self,
            Action::Repeat | Action::PadMouse | Action::FocusWindow { .. }
        )
    }

    /// `true` para ações que ficam no menu aberto ao serem escolhidas (ajustes de volume),
    /// permitindo clicar de novo, repetir pela tecla ou girar a roda sem reabrir o menu.
    pub fn stays_open_in_menu(&self) -> bool {
        matches!(self, Action::Media { op } if op.is_volume())
    }

    /// Validação estática, sem acessar o sistema.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Action::Screenshot {
                directory: Some(path),
                ..
            } if path.is_empty()
                || path.len() > 4096
                || path.contains('\0')
                || !(path.starts_with('/') || path.starts_with("~/")) =>
            {
                Err("screenshot: pasta precisa ser absoluta ou começar com ~/".into())
            }
            Action::Ocr {
                language, model, ..
            } if !valid_ocr_language(language)
                || model.as_ref().is_some_and(|m| {
                    m.is_empty()
                        || m.len() > 128
                        || !m.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')
                        })
                }) =>
            {
                Err("ocr: idioma ou modelo inválido".into())
            }
            Action::ImageTool {
                op,
                format,
                quality,
                max_width,
                percent,
            } => crate::files::validate_image(*op, *format, *quality, *max_width, *percent),
            Action::Launch { command } => match command.first() {
                Some(exe) if !exe.trim().is_empty() => Ok(()),
                _ => Err("launch: `command` precisa de um executável".into()),
            },
            Action::OpenUrl { url } => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    Ok(())
                } else {
                    Err(format!("open_url: só http(s) é aceito, recebido `{url}`"))
                }
            }
            Action::OpenPath { path } if path.trim().is_empty() => {
                Err("open_path: `path` vazio".into())
            }
            Action::Keys { combo } if combo.trim().is_empty() => Err("keys: `combo` vazio".into()),
            Action::FocusWindow { id }
                if id.trim().is_empty()
                    || id.len() > WINDOW_ID_MAX
                    || id.chars().any(char::is_control) =>
            {
                Err("focus_window: `id` inválido".into())
            }
            Action::Snippet { name } if name.trim().is_empty() => {
                Err("snippet: `name` vazio".into())
            }
            // Fase 3, Task 1.
            Action::TextAi { op, instruction } => validate_text_ai(*op, instruction.as_deref()),
            Action::Studio { open, tool } => validate_studio(open, tool.as_deref()),
            Action::Transform {
                op,
                length: Some(length),
            } => {
                if op.takes_length() {
                    crate::transform::check_password_length(*length)
                } else {
                    Err(format!(
                        "transform: `length` só vale para `password`, não para `{op}`"
                    ))
                }
            }
            _ => Ok(()),
        }
    }
}

/// Combo que o botão **segura**: só os de trocar de janela, isto é, um ou mais modificadores
/// (Alt, Meta, Ctrl, Shift) seguidos de Tab ou da crase (`grave`), como `Alt+Tab` e `Meta+Tab`.
/// Os demais (`Ctrl+V`, `Ctrl+Shift+T`…) são um toque só.
pub fn is_held_combo(combo: &str) -> bool {
    let is_any = |part: &str, names: &[&str]| {
        names
            .iter()
            .any(|name| part.trim().eq_ignore_ascii_case(name))
    };
    combo.rsplit_once('+').is_some_and(|(modifiers, key)| {
        is_any(key, &["tab", "grave"])
            && modifiers.split('+').all(|part| {
                is_any(
                    part,
                    &[
                        "alt", "meta", "super", "logo", "win", "ctrl", "control", "shift",
                    ],
                )
            })
    })
}

/// Combo segurado que troca de **janela**: com Alt ou Meta. `Ctrl+Tab` e parecidos trocam de
/// aba, então soltar não ativa janela nenhuma.
pub fn is_window_switch_combo(combo: &str) -> bool {
    is_held_combo(combo)
        && combo.split('+').any(|part| {
            ["alt", "meta", "super", "logo", "win"]
                .iter()
                .any(|name| part.trim().eq_ignore_ascii_case(name))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Task 4 — contrato TOML das ações de arquivos.
    #[test]
    fn file_actions_parse_and_validate_options() {
        #[derive(Deserialize)]
        struct Wrap {
            action: Action,
        }
        for text in [
            r#"action = { type = "image_tool", op = "convert", format = "webp" }"#,
            r#"action = { type = "image_tool", op = "compress", quality = 75 }"#,
            r#"action = { type = "image_tool", op = "resize", percent = 50 }"#,
            r#"action = { type = "image_tool", op = "strip_metadata" }"#,
            r#"action = { type = "pdf_tool", op = "merge" }"#,
            r#"action = { type = "pdf_tool", op = "split" }"#,
            r#"action = { type = "pdf_tool", op = "rotate" }"#,
        ] {
            assert!(
                toml::from_str::<Wrap>(text)
                    .expect("TOML válido")
                    .action
                    .validate()
                    .is_ok()
            );
        }
        let bad = toml::from_str::<Wrap>(
            r#"action = { type = "image_tool", op = "resize", percent = 0 }"#,
        )
        .expect("TOML");
        assert!(bad.action.validate().is_err());
        assert!(
            toml::from_str::<Wrap>(r#"action = { type = "pdf_tool", op = "delete" }"#).is_err()
        );
    }

    #[test]
    fn capture_actions_default_to_local_and_validate_options() {
        #[derive(Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parsed: Wrap = toml::from_str(r#"action = { type = "ocr" }"#).expect("TOML");
        assert_eq!(
            parsed.action,
            Action::Ocr {
                cloud_consent: false,
                language: "auto".into(),
                model: None
            }
        );
        for text in [
            r#"action = { type = "screenshot" }"#,
            r#"action = { type = "pick_color", format = "hsl" }"#,
            r#"action = { type = "ocr", cloud_consent = true, language = "por+eng" }"#,
        ] {
            assert!(
                toml::from_str::<Wrap>(text)
                    .expect("TOML")
                    .action
                    .validate()
                    .is_ok()
            );
        }
        assert!(
            Action::Screenshot {
                region: true,
                directory: Some("../x".into())
            }
            .validate()
            .is_err()
        );
        assert!(
            Action::Ocr {
                cloud_consent: false,
                language: "eng;id".into(),
                model: None
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn studio_action_parses_all_open_kinds() {
        use crate::studio::Category;
        #[derive(Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parse = |text: &str| toml::from_str::<Wrap>(text).expect("TOML válido").action;
        assert_eq!(
            parse(r#"action = { type = "studio" }"#),
            Action::Studio {
                open: StudioOpen::Last,
                tool: None
            }
        );
        let cases = [
            (
                r#"action = { type = "studio", open = { kind = "last" } }"#,
                StudioOpen::Last,
            ),
            (
                r#"action = { type = "studio", open = { kind = "category", category = "text" }, tool = "test.upper" }"#,
                StudioOpen::Category {
                    category: Category::Text,
                },
            ),
            (
                r#"action = { type = "studio", open = { kind = "set", name = "Do dia a dia" } }"#,
                StudioOpen::Set {
                    name: "Do dia a dia".into(),
                },
            ),
            (
                r#"action = { type = "studio", open = { kind = "recipe", name = "Limpar e ordenar" } }"#,
                StudioOpen::Recipe {
                    name: "Limpar e ordenar".into(),
                },
            ),
        ];
        for (text, open) in cases.clone() {
            let Action::Studio { open: got, .. } = parse(text) else {
                panic!("não é studio: {text}");
            };
            assert_eq!(got, open);
        }
        let Action::Studio { tool, .. } = parse(cases[1].0) else {
            panic!("não é studio");
        };
        assert_eq!(tool.as_deref(), Some("test.upper"));
        assert!(
            toml::from_str::<Wrap>(r#"action = { type = "studio", open = { kind = "outro" } }"#)
                .is_err()
        );

        // Ida e volta pelo argumento de linha de comando, com espaço, acento e dois-pontos.
        for open in [
            StudioOpen::Last,
            StudioOpen::Category {
                category: Category::Data,
            },
            StudioOpen::Category {
                category: Category::Pdf,
            },
            StudioOpen::Set {
                name: "Ações do dia: café".into(),
            },
            StudioOpen::Recipe {
                name: "Limpar e ordenar".into(),
            },
        ] {
            let arg = open.to_arg();
            assert_eq!(StudioOpen::from_arg(&arg), Some(open), "{arg}");
        }
        assert_eq!(
            StudioOpen::Category {
                category: Category::Text
            }
            .to_arg(),
            "category:text"
        );
        assert_eq!(StudioOpen::Last.to_arg(), "last");
        for bad in [
            "",
            "category:",
            "category:nada",
            "set:",
            "recipe",
            "outro:x",
        ] {
            assert_eq!(StudioOpen::from_arg(bad), None, "{bad}");
        }
    }

    #[test]
    fn studio_action_validates() {
        let ok = Action::Studio {
            open: StudioOpen::Set {
                name: "Misto".into(),
            },
            tool: Some("test.upper#loud".into()),
        };
        assert_eq!(ok.validate(), Ok(()));
        for (open, tool) in [
            (StudioOpen::Last, Some("x.y")),
            (StudioOpen::Last, Some("test.upper#nao_tem")),
            (StudioOpen::Set { name: " ".into() }, None),
            (
                StudioOpen::Recipe {
                    name: "a\nb".into(),
                },
                None,
            ),
        ] {
            let action = Action::Studio {
                open,
                tool: tool.map(Into::into),
            };
            assert!(action.validate().is_err(), "{action:?}");
        }
    }

    #[test]
    fn rejects_non_http_url() {
        let a = Action::OpenUrl {
            url: "file:///etc/passwd".into(),
        };
        assert!(a.validate().is_err());
    }

    #[test]
    fn dictation_mode_parses_legacy_and_mode_ids() {
        assert_eq!(DictationMode::parse("plain"), Ok(DictationMode::Plain));
        assert_eq!(DictationMode::parse("normal"), Ok(DictationMode::Plain));
        assert_eq!(DictationMode::parse("raw"), Ok(DictationMode::Plain));
        assert_eq!(DictationMode::Plain.id(), "raw");
        // Id antigo do modo padrão: vira `natural` já na leitura.
        let natural = DictationMode::parse("natural").expect("id válido");
        assert_eq!(DictationMode::parse("corrigido"), Ok(natural));
        assert_eq!(String::from(natural), "natural");
        assert_eq!(
            DictationMode::parse("post_process"),
            Ok(DictationMode::PostProcess)
        );
        let topicos = DictationMode::parse("topicos").expect("id válido");
        assert_eq!(topicos.id(), "topicos");
        assert_eq!(String::from(topicos), "topicos");
        assert_eq!(String::from(DictationMode::Plain), "plain");
        for bad in ["", "Tópicos", "a b", "../x", &"x".repeat(MODE_ID_MAX + 1)] {
            assert!(DictationMode::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            ModeId::new(&"x".repeat(MODE_ID_MAX)).map(|m| m.as_str().len()),
            Some(MODE_ID_MAX)
        );
    }

    #[test]
    fn dictation_action_parses_from_toml() {
        #[derive(Debug, Deserialize)]
        struct Wrap {
            action: Action,
        }
        for mode in ["plain", "post_process", "profissional"] {
            let src = format!("action = {{ type = \"dictation\", mode = \"{mode}\" }}\n");
            let parsed: Wrap = toml::from_str(&src).expect("toml");
            let Action::Dictation { mode: parsed } = parsed.action else {
                panic!("ação de ditado");
            };
            assert_eq!(parsed, DictationMode::parse(mode).expect("modo"));
            // `into = "String"` devolve a mesma grafia.
            assert_eq!(String::from(parsed), mode);
        }
        let bad = "action = { type = \"dictation\", mode = \"X!\" }\n";
        assert!(toml::from_str::<Wrap>(bad).is_err());
    }

    #[test]
    fn clipboard_history_action_parses_from_toml() {
        #[derive(Debug, Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parsed: Wrap =
            toml::from_str("action = { type = \"clipboard_history\" }\n").expect("toml");
        assert_eq!(parsed.action, Action::ClipboardHistory);
        assert!(parsed.action.validate().is_ok());
    }

    // Fase 3, Task 1.
    #[test]
    fn text_ai_action_parses_and_validates() {
        #[derive(Debug, Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parse = |src: &str| toml::from_str::<Wrap>(src).map(|w| w.action);
        for op in [
            TextAiOp::Corrigir,
            TextAiOp::Traduzir,
            TextAiOp::TraduzirEn,
            TextAiOp::TraduzirPt,
            TextAiOp::Resumir,
            TextAiOp::Formal,
            TextAiOp::Informal,
            TextAiOp::MaisCurto,
        ] {
            let src = format!("action = {{ type = \"text_ai\", op = \"{}\" }}\n", op.id());
            let a = parse(&src).expect("toml");
            assert_eq!(
                a,
                Action::TextAi {
                    op,
                    instruction: None
                }
            );
            assert!(a.validate().is_ok(), "{op:?}");
        }
        let custom = parse(
            "action = { type = \"text_ai\", op = \"custom\", instruction = \"Em tom de pirata.\" }\n",
        )
        .expect("toml");
        assert!(custom.validate().is_ok());
        let no_instr = parse("action = { type = \"text_ai\", op = \"custom\" }\n").expect("toml");
        assert!(no_instr.validate().is_err());
        let blank = Action::TextAi {
            op: TextAiOp::Custom,
            instruction: Some("  ".into()),
        };
        assert!(blank.validate().is_err());
        let huge = Action::TextAi {
            op: TextAiOp::Custom,
            instruction: Some("x".repeat(crate::rewrite::MAX_INSTRUCTION_BYTES + 1)),
        };
        assert!(huge.validate().is_err());
        let stray = Action::TextAi {
            op: TextAiOp::Resumir,
            instruction: Some("ignorada".into()),
        };
        assert!(stray.validate().is_err());
        assert!(parse("action = { type = \"text_ai\", op = \"inventada\" }\n").is_err());
    }

    #[test]
    fn transform_action_parses_from_toml_and_validates() {
        #[derive(Debug, Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parse = |src: &str| toml::from_str::<Wrap>(src).map(|w| w.action);
        let a = parse("action = { type = \"transform\", op = \"snake_case\" }\n").expect("toml");
        assert_eq!(
            a,
            Action::Transform {
                op: TransformOp::SnakeCase,
                length: None
            }
        );
        assert!(a.validate().is_ok());
        let pw = parse("action = { type = \"transform\", op = \"password\", length = 32 }\n")
            .expect("toml");
        assert!(pw.validate().is_ok());
        for bad_len in [0, 7, 129, 10_000] {
            let a = Action::Transform {
                op: TransformOp::Password,
                length: Some(bad_len),
            };
            assert!(a.validate().is_err(), "{bad_len}");
        }
        // `length` em outra operação é engano de config.
        let a = Action::Transform {
            op: TransformOp::Upper,
            length: Some(20),
        };
        assert!(a.validate().is_err());
        assert!(parse("action = { type = \"transform\", op = \"nao_existe\" }\n").is_err());
        assert!(parse("action = { type = \"transform\" }\n").is_err());
        // Todas as operações têm id em TOML igual ao `as_str`.
        for op in TransformOp::ALL {
            let src = format!("action = {{ type = \"transform\", op = \"{op}\" }}\n");
            let a = parse(&src).expect("op conhecida");
            assert_eq!(a, Action::Transform { op, length: None });
        }
    }

    #[test]
    fn rejects_empty_launch() {
        assert!(Action::Launch { command: vec![] }.validate().is_err());
        assert!(
            Action::Launch {
                command: vec![" ".into()]
            }
            .validate()
            .is_err()
        );
    }

    // Leva 1, Task 3 — Repetir.
    #[test]
    fn repeat_parses_and_every_other_action_is_repeatable() {
        #[derive(Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parse = |text: &str| toml::from_str::<Wrap>(text).expect("TOML").action;
        assert_eq!(parse(r#"action = { type = "repeat" }"#), Action::Repeat);
        for text in [
            r#"action = { type = "text_ai", op = "corrigir" }"#,
            r#"action = { type = "transform", op = "upper" }"#,
            r#"action = { type = "image_tool", op = "strip_metadata" }"#,
            r#"action = { type = "pdf_tool", op = "merge" }"#,
            r#"action = { type = "screenshot" }"#,
            r#"action = { type = "ocr" }"#,
            r#"action = { type = "pick_color" }"#,
            r#"action = { type = "snippet", name = "Oi" }"#,
            r#"action = { type = "snippets" }"#,
            r#"action = { type = "dictation" }"#,
            r#"action = { type = "launch", command = ["x"] }"#,
            r#"action = { type = "keys", combo = "ctrl+c" }"#,
            r#"action = { type = "dictation_cancel" }"#,
            r#"action = { type = "clipboard_history" }"#,
            r#"action = { type = "studio" }"#,
            r#"action = { type = "open_url", url = "https://x" }"#,
            r#"action = { type = "open_path", path = "/" }"#,
        ] {
            assert!(parse(text).repeatable(), "{text}");
        }
        assert!(!Action::Repeat.repeatable());
    }

    #[test]
    fn ask_ai_action_parses_and_repeats() {
        let a: Action = toml::from_str::<std::collections::BTreeMap<String, Action>>(
            "action = { type = \"ask_ai\" }",
        )
        .expect("toml")
        .remove("action")
        .expect("action");
        assert_eq!(a, Action::AskAi);
        assert!(a.repeatable());
        assert!(a.validate().is_ok());
    }

    #[test]
    fn paste_as_and_media_parse_from_toml_and_validate() {
        #[derive(Debug, Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parse = |src: &str| toml::from_str::<Wrap>(src).map(|w| w.action);
        for format in PasteFormat::ALL {
            let src = format!(
                "action = {{ type = \"paste_as\", format = \"{}\" }}\n",
                format.id()
            );
            let a = parse(&src).expect("paste_as válido");
            assert_eq!(a, Action::PasteAs { format });
            assert!(a.validate().is_ok());
            assert!(a.repeatable());
        }
        for op in MediaOp::ALL {
            let src = format!("action = {{ type = \"media\", op = \"{}\" }}\n", op.id());
            let a = parse(&src).expect("media válido");
            assert_eq!(a, Action::Media { op });
            assert!(a.validate().is_ok());
            assert!(a.repeatable());
        }
        assert!(parse("action = { type = \"paste_as\", format = \"invalido\" }\n").is_err());
        assert!(parse("action = { type = \"media\", op = \"invalido\" }\n").is_err());
    }

    #[test]
    fn pin_region_parses_roundtrips_and_validates() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parsed: Wrap =
            toml::from_str("action = { type = \"pin_region\" }\n").expect("pin_region válido");
        assert_eq!(parsed.action, Action::PinRegion);
        assert!(parsed.action.validate().is_ok());
        assert!(parsed.action.repeatable());
        let serialized = toml::to_string(&parsed).expect("serializa");
        let reparsed: Wrap = toml::from_str(&serialized).expect("reparse");
        assert_eq!(reparsed.action, Action::PinRegion);
    }

    #[test]
    fn only_window_switch_combos_are_held() {
        for c in [
            "Alt+Tab",
            "Alt+Shift+Tab",
            "Meta+Tab",
            "super + tab",
            "Alt+grave",
            "meta+shift+Grave",
        ] {
            assert!(is_held_combo(c), "{c}");
        }
        for c in [
            "ctrl+v",
            "ctrl+shift+t",
            "Shift+F10",
            "alt+f4",
            "meta+d",
            "f5",
            "tab",
            "grave",
            "super",
            "ctrl+shift",
            "a+tab",
            "tab+alt",
            "alt+",
            "",
        ] {
            assert!(!is_held_combo(c), "{c}");
        }
    }

    // Leva 3, Task 1.
    #[test]
    fn paste_next_parses_from_toml() {
        #[derive(Deserialize)]
        struct Wrap {
            action: Action,
        }
        let parsed: Wrap = toml::from_str("action = { type = \"paste_next\" }\n").expect("toml");
        assert_eq!(parsed.action, Action::PasteNext);
        assert!(parsed.action.validate().is_ok());
    }

    // Leva 3b, Task 12.
    #[test]
    fn window_switcher_defaults_to_kde_and_focus_window_validates_id() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            #[serde(default)]
            switcher: WindowSwitcher,
            action: Action,
        }
        assert_eq!(WindowSwitcher::default(), WindowSwitcher::Kde);
        let parsed: Wrap =
            toml::from_str("action = { type = \"focus_window\", id = \"{abc-123}\" }\n")
                .expect("toml");
        assert_eq!(parsed.switcher, WindowSwitcher::Kde);
        assert_eq!(
            parsed.action,
            Action::FocusWindow {
                id: "{abc-123}".into()
            }
        );
        assert!(parsed.action.validate().is_ok());
        assert!(!parsed.action.repeatable());

        let radial: Wrap = toml::from_str(
            "switcher = \"radial\"\naction = { type = \"focus_window\", id = \"w1\" }\n",
        )
        .expect("radial");
        assert_eq!(radial.switcher, WindowSwitcher::Radial);

        assert!(Action::FocusWindow { id: "".into() }.validate().is_err());
        assert!(
            Action::FocusWindow { id: "a\nb".into() }
                .validate()
                .is_err()
        );
        assert!(
            Action::FocusWindow {
                id: "x".repeat(257)
            }
            .validate()
            .is_err()
        );
        assert!(
            toml::from_str::<Wrap>(
                "switcher = \"outro\"\naction = { type = \"focus_window\", id = \"w1\" }\n"
            )
            .is_err()
        );
    }

    #[test]
    fn ask_screen_has_no_settings_of_its_own() {
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Item {
            action: Action,
        }
        let parsed: Item = toml::from_str(r#"action = { type = "ask_screen" }"#).expect("TOML");
        assert_eq!(parsed.action, Action::AskScreen);
        assert!(parsed.action.validate().is_ok());
        let written = toml::to_string(&parsed).expect("TOML");
        assert!(written.contains("ask_screen") && !written.contains("cloud_consent"));
    }
}
