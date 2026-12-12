//! Modos de ditado: configuração `[dictation]`, resolução dos modos e a fila de
//! sessões que associa o texto do hook do Handy ao modo escolhido no gesto.
//! Base: `docs/research/11-modos-de-ditado.md` §3 (decisão D12).

use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::action::{DictationMode, ModeId, TextAiOp, VOICE_EDIT_MODE_ID, canonical_mode_id};
use crate::rewrite::{MAX_INSTRUCTION_BYTES, ModeSpec, Style};

/// Provedor dos modos de IA sem configuração: a assinatura ChatGPT (`kind = "chatgpt"`). O
/// embutido não declara consentimento ([`ProviderConfig::chatgpt_builtin`]): o texto só sai da
/// máquina depois que o usuário aceita no `toolboxd chatgpt login` (o aceite fica no Secret
/// Service) ou declara `consent = true`.
pub const DEFAULT_PROVIDER: &str = "chatgpt";

/// Provedor embutido LEGADO: o Ollama local que era o padrão antes do lote F3. Só existe para
/// que configs antigas com `default_provider = "local"` (ou um modo com `provider = "local"`)
/// sem o bloco `[dictation.providers.local]` continuem válidas. Não é o padrão e não aparece no
/// modelo de config.
pub const LEGACY_LOCAL_PROVIDER: &str = "local";

/// Modos que vêm prontos, com o estilo de cada um. `raw` é o ditado sem IA (`DictationMode::Plain`);
/// ids antigos: `plain`/`normal` (= `raw`) e `corrigido` (= `natural`). Um modo do usuário
/// (`[[dictation.modes]]` com `instruction`, por exemplo `id = "custom"`) tem o estilo `Custom`.
pub const BUILTIN_MODES: [(&str, &str, Style); 9] = [
    ("raw", "Sem IA", Style::Raw),
    ("clean", "Limpo", Style::Clean),
    ("natural", "Natural", Style::Natural),
    ("profissional", "Profissional", Style::Profissional),
    ("conciso", "Conciso", Style::Conciso),
    ("programacao", "Programação", Style::Programacao),
    ("topicos", "Tópicos", Style::Topicos),
    ("prompt", "Prompt para IA", Style::Prompt),
    (
        VOICE_EDIT_MODE_ID,
        "Editar por voz",
        Style::Text(TextAiOp::Custom),
    ),
];

/// Ids que viraram modos prontos no Smart Dictation. Antes, `[[dictation.modes]]` com um deles e
/// `instruction` era um modo do usuário: continua sendo (`Custom`, sem as checagens do pronto), e
/// [`DictationConfig::warnings`] avisa no log e no `doctor`.
const NEW_BUILTIN_IDS: [&str; 4] = ["clean", "natural", "conciso", "prompt"];

/// Modo do usuário de antes do Smart Dictation com um id que agora é pronto.
fn legacy_custom(m: &ModeConfig) -> bool {
    NEW_BUILTIN_IDS.contains(&m.id.as_str()) && m.instruction.is_some()
}

/// Ids reservados que não podem nomear um modo do usuário (todos são o `raw` ou o do Handy).
const RESERVED_IDS: [&str; 4] = ["raw", "plain", "normal", "post_process"];

/// Quem cola o texto final (variante e2 só depois de validada ao vivo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteBy {
    #[default]
    Handy,
    Toolbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// API nativa `/api/chat`.
    Ollama,
    /// `/chat/completions` (OpenAI, OpenRouter, Groq, Ollama `/v1`).
    OpenaiCompatible,
    /// Sign in with ChatGPT: a cota da assinatura ChatGPT do usuário, pela Responses API
    /// (`POST https://api.openai.com/v1/responses`) com o token do `toolboxd chatgpt login`.
    /// Sem `secret` (os tokens ficam no Secret Service) e com `base_url` fixa.
    Chatgpt,
}

/// Única base aceita para `kind = "chatgpt"` (documentação SIWC: não usar o `backend-api`).
pub const CHATGPT_BASE_URL: &str = "https://api.openai.com/v1";

/// `[dictation.providers.<nome>]`. A chave nunca fica aqui: `secret` é só o
/// nome dela no armazenamento de segredos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    /// Obrigatória, exceto em `chatgpt` (vazia = [`CHATGPT_BASE_URL`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    /// Obrigatório, exceto em `chatgpt` (vazio = o primeiro modelo listável da família mais
    /// rápida da conta).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// Consentimento para mandar texto a um host fora do loopback. Omitido (`None`) num
    /// remoto comum = sem consentimento. Em `chatgpt`, omitido = vale o aceite registrado pelo
    /// `toolboxd chatgpt login`; `false` explícito revoga mesmo com o aceite registrado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent: Option<bool>,
}

impl ProviderConfig {
    pub fn local_ollama() -> Self {
        Self {
            kind: ProviderKind::Ollama,
            base_url: "http://127.0.0.1:11434".into(),
            model: "qwen3:4b".into(),
            secret: None,
            consent: None,
        }
    }

    /// Assinatura ChatGPT sem consentimento declarado: o provedor embutido de
    /// [`DEFAULT_PROVIDER`]. Recusa mandar texto (o original é colado) até o usuário aceitar no
    /// `toolboxd chatgpt login` ou declarar `consent = true`.
    pub fn chatgpt_builtin() -> Self {
        Self {
            kind: ProviderKind::Chatgpt,
            base_url: String::new(),
            model: String::new(),
            secret: None,
            consent: None,
        }
    }

    /// `consent = true` declarado no config.
    pub fn consent_declared(&self) -> bool {
        self.consent == Some(true)
    }

    /// O host da URL é loopback (`127.0.0.0/8`, `::1`, `localhost`)? `chatgpt` nunca é.
    pub fn is_local(&self) -> bool {
        self.kind != ProviderKind::Chatgpt && url_host(&self.base_url).is_some_and(is_loopback_host)
    }

    /// Base efetiva, sem `/` no fim.
    pub fn effective_base_url(&self) -> &str {
        match self.kind {
            ProviderKind::Chatgpt => CHATGPT_BASE_URL,
            _ => self.base_url.trim_end_matches('/'),
        }
    }

    fn validate(&self, name: &str, errors: &mut Vec<String>) {
        let field = format!("dictation.providers.{name}");
        if self.kind == ProviderKind::Chatgpt {
            self.validate_chatgpt(&field, errors);
            return;
        }
        let https = self.base_url.starts_with("https://");
        let http = self.base_url.starts_with("http://");
        match url_host(&self.base_url) {
            Some(_) if https || http => {}
            _ => errors.push(format!(
                "{field}.base_url precisa ser http(s)://host[:porta]"
            )),
        }
        if http && !self.is_local() {
            errors.push(format!(
                "{field}.base_url: http sem TLS só em loopback (use https)"
            ));
        }
        if !self.is_local() && !self.consent_declared() {
            errors.push(format!(
                "{field}: provedor remoto exige `consent = true` (o texto ditado sai da máquina)"
            ));
        }
        if self.model.trim().is_empty() {
            errors.push(format!("{field}.model vazio"));
        }
        if let Some(secret) = &self.secret {
            let name_ok = !secret.is_empty()
                && secret.len() <= 64
                && secret
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
            // Prefixos de chaves conhecidas: a chave foi colada no lugar do nome.
            let looks_like_key = ["sk-", "sk_", "gsk_", "AIza", "xai-"]
                .iter()
                .any(|p| secret.starts_with(p))
                || secret.len() > 40;
            if !name_ok || looks_like_key {
                errors.push(format!(
                    "{field}.secret deve ser o NOME do segredo, não a chave (a chave fica em \
                     ~/.config/toolbox/secrets.toml, 0600)"
                ));
            }
        }
    }
}

impl ProviderConfig {
    fn validate_chatgpt(&self, field: &str, errors: &mut Vec<String>) {
        if !self.base_url.is_empty() && self.base_url.trim_end_matches('/') != CHATGPT_BASE_URL {
            errors.push(format!(
                "{field}.base_url: kind = \"chatgpt\" só usa {CHATGPT_BASE_URL} (omita o campo)"
            ));
        }
        // Sem `consent` aqui: o aceite pode vir do `toolboxd chatgpt login` (Secret Service),
        // conferido antes de cada envio; `consent = false` revoga.
        if self.secret.is_some() {
            errors.push(format!(
                "{field}.secret: kind = \"chatgpt\" não usa chave; entre com `toolboxd chatgpt login`"
            ));
        }
        let model_ok = self.model.len() <= 128
            && self
                .model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
        if !model_ok {
            errors.push(format!("{field}.model inválido"));
        }
    }
}

/// Host de uma URL `http(s)://host[:porta][/...]`, sem colchetes no IPv6.
fn url_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        // Credenciais na URL: recusadas.
        return None;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split_once(']')?.0
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `[[dictation.modes]]`: muda um modo pronto ou cria um novo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeConfig {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Substitui a instrução padrão do modo; obrigatória num modo novo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DictationConfig {
    /// Modo do avançar longo quando o botão não diz outro.
    pub default_mode: DictationMode,
    /// Provedor dos modos que não escolhem um.
    pub default_provider: String,
    pub paste: PasteBy,
    /// `app_id`s de terminais: quebras de linha viram espaço.
    pub terminal_apps: Vec<String>,
    /// Termos com grafia aprovada (nomes, siglas).
    pub glossary: Vec<String>,
    /// Somam-se aos embutidos [`DEFAULT_PROVIDER`] (sem consentimento declarado) e
    /// [`LEGACY_LOCAL_PROVIDER`] (legado), que podem ser sobrescritos.
    pub providers: BTreeMap<String, ProviderConfig>,
    pub modes: Vec<ModeConfig>,
}

impl Default for DictationConfig {
    fn default() -> Self {
        Self {
            default_mode: default_dictation_mode(),
            default_provider: DEFAULT_PROVIDER.into(),
            paste: PasteBy::Handy,
            terminal_apps: default_terminal_apps(),
            glossary: Vec::new(),
            providers: BTreeMap::new(),
            modes: Vec::new(),
        }
    }
}

/// Id do modo padrão: todo ditado passa pela IA (decisão do usuário, lote F3), no modo natural
/// do Smart Dictation. `corrigido`, o padrão anterior, é o mesmo modo.
pub const DEFAULT_MODE_ID: &str = "natural";

/// Modo padrão do ditado: [`DEFAULT_MODE_ID`], um modo de IA pronto.
pub fn default_dictation_mode() -> DictationMode {
    // `DEFAULT_MODE_ID` é uma constante válida (`[a-z0-9_-]`, curta): o `Plain` nunca é
    // alcançado; está aqui só para não haver `expect` fora de teste.
    DictationMode::parse(DEFAULT_MODE_ID).unwrap_or(DictationMode::Plain)
}

/// Terminais conhecidos, pelo `app_id` do KWin (comparado sem caixa): o nome de
/// reverse-DNS e o nome curto, que muda com a versão e o empacotamento (Flatpak, distro).
pub fn default_terminal_apps() -> Vec<String> {
    [
        "org.kde.konsole",
        "konsole",
        "org.kde.yakuake",
        "yakuake",
        "kitty",
        "Alacritty",
        "foot",
        "footclient",
        "com.mitchellh.ghostty",
        "ghostty",
        "org.wezfurlong.wezterm",
        "wezterm",
        "org.gnome.Ptyxis",
        "ptyxis",
        "org.gnome.Console",
        "kgx",
        "org.gnome.Terminal",
        "gnome-terminal-server",
        "xterm",
        "com.gexperts.Tilix",
        "terminator",
        "xfce4-terminal",
    ]
    .map(String::from)
    .to_vec()
}

/// Editores com terminal integrado (VS Code, Code OSS, VSCodium). O `app_id` não diz se o
/// foco está no editor ou no terminal, então no modo `programacao` eles contam como
/// terminal (o caso perigoso: um Enter colado executaria o comando). Nos outros modos, não.
pub const EMBEDDED_TERMINAL_APPS: [&str; 7] = [
    "code",
    "code-oss",
    "codium",
    "code-url-handler",
    "com.visualstudio.code",
    "com.vscodium.codium",
    "vscodium",
];

const MAX_GLOSSARY: usize = 200;
const MAX_MODES: usize = 32;

impl DictationConfig {
    /// `consent` declarado em `[dictation.providers.chatgpt]`. `Some(false)` revoga o envio
    /// ao ChatGPT também para o OCR de imagens (Fase 3, Task 3); `None` = omitido.
    pub fn chatgpt_consent(&self) -> Option<bool> {
        self.providers.get(DEFAULT_PROVIDER).and_then(|p| p.consent)
    }

    /// Provedor efetivo: o do usuário, ou um embutido: `chatgpt` (sem consentimento declarado)
    /// ou o `local` legado (Ollama em loopback, só para configs antigas).
    pub fn provider(&self, name: &str) -> Option<ProviderConfig> {
        if let Some(p) = self.providers.get(name) {
            return Some(p.clone());
        }
        match name {
            DEFAULT_PROVIDER => Some(ProviderConfig::chatgpt_builtin()),
            LEGACY_LOCAL_PROVIDER => Some(ProviderConfig::local_ollama()),
            _ => None,
        }
    }

    /// `[[dictation.modes]]` do modo `id` (já canônico), aceitando o id antigo no config. Com o
    /// id antigo e o novo juntos (`corrigido` e `natural`), vale o novo: o alias cede.
    fn mode_config(&self, id: &str) -> Option<&ModeConfig> {
        self.modes
            .iter()
            .find(|m| m.id == id)
            .or_else(|| self.modes.iter().find(|m| canonical_mode_id(&m.id) == id))
    }

    /// Avisos que não invalidam a configuração (log do daemon e `doctor`).
    pub fn warnings(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .modes
            .iter()
            .filter(|m| legacy_custom(m))
            .map(|m| {
                format!(
                    "dictation.modes `{}`: o id agora é de um modo pronto; mantido como modo do \
                     usuário (a sua instrução, sem as checagens do pronto). Para usar o pronto, \
                     dê outro id a este modo",
                    m.id
                )
            })
            .collect();
        let has = |id: &str| self.modes.iter().any(|m| m.id == id);
        if has("natural") && has("corrigido") {
            out.push(
                "dictation.modes: `corrigido` e `natural` juntos; vale o `natural` e o \
                 `corrigido` (id antigo do mesmo modo) é ignorado"
                    .into(),
            );
        }
        out
    }

    /// Modo resolvido. `Plain` é o `raw`; `PostProcess` fica com o Handy (sem
    /// reescrita no ToolBox); `None` para um id que não existe.
    pub fn mode(&self, mode: DictationMode) -> Option<ModeSpec> {
        let id = match mode {
            DictationMode::Plain => "raw",
            DictationMode::PostProcess => {
                return Some(ModeSpec {
                    id: "post_process".into(),
                    style: Style::Raw,
                    instruction: String::new(),
                    provider: None,
                });
            }
            DictationMode::Mode(_) => canonical_mode_id(mode.id()),
        };
        let builtin = BUILTIN_MODES.iter().find(|(b, _, _)| *b == id);
        let custom = self.mode_config(id);
        let style = match (builtin, custom) {
            (Some(_), Some(m)) if legacy_custom(m) => Style::Custom,
            (Some((_, _, style)), _) => *style,
            (None, Some(_)) => Style::Custom,
            (None, None) => return None,
        };
        let instruction = custom
            .and_then(|m| m.instruction.clone())
            .unwrap_or_else(|| style.instruction().into());
        let provider = (style != Style::Raw).then(|| {
            custom
                .and_then(|m| m.provider.clone())
                .unwrap_or_else(|| self.default_provider.clone())
        });
        Some(ModeSpec {
            id: id.into(),
            style,
            instruction,
            provider,
        })
    }

    /// Ids e rótulos de todos os modos (prontos primeiro), para menus e tray.
    pub fn mode_labels(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = BUILTIN_MODES
            .iter()
            .map(|(id, label, _)| {
                let custom = self.mode_config(id);
                let label = custom
                    .and_then(|m| m.label.clone())
                    .unwrap_or((*label).into());
                ((*id).into(), label)
            })
            .collect();
        for m in &self.modes {
            if !is_builtin(&m.id) {
                out.push((
                    m.id.clone(),
                    m.label.clone().unwrap_or_else(|| m.id.clone()),
                ));
            }
        }
        out
    }

    /// Confere um modo usado por um botão ou item de menu.
    pub fn check_mode(&self, mode: DictationMode, field: &str, errors: &mut Vec<String>) {
        if self.mode(mode).is_none() {
            errors.push(format!(
                "{field}: modo de ditado `{}` não existe (prontos: raw, clean, natural, \
                 profissional, conciso, programacao, topicos, prompt, editar; outros em \
                 [[dictation.modes]])",
                mode.id()
            ));
        }
    }

    pub fn validate(&self, errors: &mut Vec<String>) {
        for (name, provider) in &self.providers {
            if ModeId::new(name).is_none() {
                errors.push(format!(
                    "dictation.providers.{name}: nome inválido (use [a-z0-9_-])"
                ));
            }
            provider.validate(name, errors);
        }
        if self.provider(&self.default_provider).is_none() {
            errors.push(format!(
                "dictation.default_provider `{}` não existe",
                self.default_provider
            ));
        }
        if self.modes.len() > MAX_MODES {
            errors.push(format!("dictation.modes: no máximo {MAX_MODES} modos"));
        }
        let mut seen = std::collections::HashSet::new();
        for (index, m) in self.modes.iter().enumerate() {
            let field = format!("dictation.modes[{index}]");
            if !matches!(DictationMode::parse(&m.id), Ok(DictationMode::Mode(_)))
                || RESERVED_IDS.contains(&m.id.as_str())
            {
                errors.push(format!(
                    "{field}.id `{}` inválido ou reservado (raw, plain, normal, post_process)",
                    m.id
                ));
            }
            // Id exato repetido é erro; `corrigido` e `natural` juntos só dão aviso
            // ([`DictationConfig::warnings`]).
            if !seen.insert(m.id.as_str()) {
                errors.push(format!("{field}.id `{}` repetido", m.id));
            }
            if m.label.as_deref().is_some_and(|l| l.trim().is_empty()) {
                errors.push(format!("{field}.label vazio"));
            }
            if let Some(provider) = &m.provider
                && self.provider(provider).is_none()
            {
                errors.push(format!("{field}.provider `{provider}` não existe"));
            }
            let builtin = is_builtin(&m.id);
            match &m.instruction {
                None if !builtin => {
                    errors.push(format!("{field}: modo novo precisa de `instruction`"));
                }
                Some(text) if text.trim().is_empty() || text.len() > MAX_INSTRUCTION_BYTES => {
                    errors.push(format!(
                        "{field}.instruction vazia ou maior que {MAX_INSTRUCTION_BYTES} bytes"
                    ));
                }
                _ => {}
            }
        }
        self.check_mode(self.default_mode, "dictation.default_mode", errors);
        if self.terminal_apps.iter().any(|a| a.trim().is_empty()) {
            errors.push("dictation.terminal_apps com app vazio".into());
        }
        if self.glossary.len() > MAX_GLOSSARY || self.glossary.iter().any(|t| t.len() > 100) {
            errors.push(format!(
                "dictation.glossary: até {MAX_GLOSSARY} termos de até 100 bytes"
            ));
        }
    }
}

/// `id` (atual ou antigo) é de um modo pronto?
fn is_builtin(id: &str) -> bool {
    let id = canonical_mode_id(id);
    BUILTIN_MODES.iter().any(|(b, _, _)| *b == id)
}

/// Máximo de sessões na fila (o pipeline do Handy é sequencial).
pub const MAX_SESSIONS: usize = 4;
/// Idade máxima, desde a parada, para uma sessão casar com o texto do hook.
pub const SESSION_MAX_AGE: Duration = Duration::from_secs(90);

/// Quanto tempo uma sessão de janela descartada (cartão fechado ou vencido) ainda absorve um
/// hook tardio. Curto de propósito: depois disso o próximo texto do Handy é um ditado novo
/// (por exemplo, direto no atalho do Handy) e não pode ser engolido.
pub const DISCARD_GRACE: Duration = Duration::from_secs(5);

/// Texto selecionado mantido só na memória de uma sessão de "Editar por voz".
/// O `Debug` é opaco: nunca registra o texto selecionado nem o `app_id`.
#[derive(Clone, PartialEq, Eq)]
pub struct VoiceSelection {
    pub text: Arc<str>,
    pub app_id: Option<String>,
    /// Identificador único da janela de origem (`internalId` no KWin), quando conhecido.
    pub window_id: Option<String>,
    pub focus_at: u64,
    /// Época de pausa da sessão (logind) no momento em que a seleção foi lida.
    pub session_at: u64,
}

impl std::fmt::Debug for VoiceSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceSelection")
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// Identifica uma janela do ToolBox e uma sessão de gravação específica dela.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowTarget {
    pub window_id: u64,
    pub generation: u64,
}

/// Para onde vai o texto transcrito pelo hook do Handy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DictationTarget {
    /// Fluxo padrão: o texto volta ao Handy para ser colado no app em foco.
    #[default]
    Paste,
    /// Entrega em memória a uma janela do ToolBox (prévia ou cartão); o hook responde vazio.
    Window(WindowTarget),
}

/// Registro em memória de receptores ativos por janela, conferindo `window_id` e `generation`.
/// Sessões vencidas ou de gerações substituídas são descartadas em `take`.
#[derive(Debug)]
pub struct WindowTargetRegistry<T> {
    entries: BTreeMap<u64, (u64, T)>,
}

impl<T> Default for WindowTargetRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> WindowTargetRegistry<T> {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Registra o receptor de `target`, substituindo qualquer geração anterior da mesma janela.
    /// Devolve o receptor antigo, se havia um.
    pub fn register(&mut self, target: WindowTarget, sink: T) -> Option<T> {
        self.entries
            .insert(target.window_id, (target.generation, sink))
            .map(|(_, old)| old)
    }

    /// O receptor exato `(window_id, generation)` ainda está ativo?
    pub fn is_active(&self, target: WindowTarget) -> bool {
        self.entries
            .get(&target.window_id)
            .is_some_and(|(generation, _)| *generation == target.generation)
    }

    /// Remove o receptor só se `window_id` e `generation` baterem.
    pub fn unregister(&mut self, target: WindowTarget) -> bool {
        if self.is_active(target) {
            self.entries.remove(&target.window_id);
            true
        } else {
            false
        }
    }

    /// Retira o receptor para entrega se `window_id` e `generation` baterem; senão descarta.
    pub fn take(&mut self, target: WindowTarget) -> Option<T> {
        if !self.is_active(target) {
            return None;
        }
        self.entries.remove(&target.window_id).map(|(_, sink)| sink)
    }

    /// Esvazia o registro devolvendo os receptores pendentes (para cancelamento).
    pub fn drain_all(&mut self) -> Vec<T> {
        std::mem::take(&mut self.entries)
            .into_values()
            .map(|(_, sink)| sink)
            .collect()
    }
}

/// Sessão retirada da fila quando a transcrição chega pelo hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakenSession {
    pub mode: DictationMode,
    pub started: Instant,
    pub selection: Option<VoiceSelection>,
    pub target: DictationTarget,
    /// `true` quando o próprio Handy encerrou a gravação de uma janela antes do segundo clique.
    pub ended_by_handy: bool,
    /// `true` quando a sessão de janela foi cancelada ou venceu, mas permaneceu na fila para
    /// descartar o hook tardio com `OK 0` em vez de deixá-lo colar no fluxo comum.
    pub discarded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Session {
    mode: DictationMode,
    started: Instant,
    stopped: Option<Instant>,
    selection: Option<VoiceSelection>,
    target: DictationTarget,
    discarded: bool,
    /// Quando virou descarte (a absorção do hook tardio vale até `DISCARD_GRACE` depois).
    discarded_at: Option<Instant>,
}

/// Fila pura de ditados do ToolBox, do toggle de início até o texto chegar
/// pelo hook. Sem sessão casável, o hook devolve o texto intacto.
#[derive(Debug, Default)]
pub struct SessionQueue {
    sessions: VecDeque<Session>,
}

impl SessionQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle de início bem-sucedido. A mais antiga sai se a fila estiver cheia.
    pub fn push(&mut self, mode: DictationMode, now: Instant) {
        self.push_with_target(mode, now, None, DictationTarget::Paste);
    }

    /// Descarta sessões paradas de colagem cuja idade passou de [`SESSION_MAX_AGE`] (e libera a
    /// seleção). Sessões com destino de janela vencidas são marcadas como `discarded` em vez de
    /// removidas, para que um hook tardio continue sendo suprimido (`OK 0`) e nunca caia na
    /// colagem comum.
    fn prune_expired(&mut self, now: Instant) {
        self.sessions.retain_mut(|s| {
            if s.discarded {
                // O descarte vale só por um prazo curto desde que foi marcado.
                return s
                    .discarded_at
                    .is_none_or(|t| now.saturating_duration_since(t) <= DISCARD_GRACE);
            }
            let expired = s
                .stopped
                .is_some_and(|t| now.saturating_duration_since(t) > SESSION_MAX_AGE);
            if !expired {
                return true;
            }
            if matches!(s.target, DictationTarget::Window(_)) {
                s.discarded = true;
                s.discarded_at = Some(now);
                s.selection = None;
                true
            } else {
                false
            }
        });
    }

    /// Toggle de início bem-sucedido, com a seleção opcional do modo "Editar por voz".
    pub fn push_with_selection(
        &mut self,
        mode: DictationMode,
        now: Instant,
        selection: Option<VoiceSelection>,
    ) {
        self.push_with_target(mode, now, selection, DictationTarget::Paste);
    }

    /// Toggle de início bem-sucedido, com seleção opcional e destino explícito (colar ou janela).
    pub fn push_with_target(
        &mut self,
        mode: DictationMode,
        now: Instant,
        selection: Option<VoiceSelection>,
        target: DictationTarget,
    ) {
        self.prune_expired(now);
        // Descartes recentes ficam: o hook tardio do cartão cancelado ainda pode chegar antes
        // do texto desta gravação. Eles expiram sozinhos em `prune_expired`.
        if self.sessions.len() >= MAX_SESSIONS {
            self.sessions.pop_front();
        }
        self.sessions.push_back(Session {
            mode,
            started: now,
            stopped: None,
            selection,
            target,
            discarded: false,
            discarded_at: None,
        });
    }

    /// Modo da sessão mais recente ainda gravando (para o rótulo da pílula de gravação).
    pub fn active_mode(&self) -> Option<DictationMode> {
        self.sessions
            .iter()
            .rev()
            .find(|s| s.stopped.is_none())
            .map(|s| s.mode)
    }

    /// Destino da sessão mais recente ainda gravando.
    pub fn active_target(&self) -> Option<DictationTarget> {
        self.sessions
            .iter()
            .rev()
            .find(|s| s.stopped.is_none())
            .map(|s| s.target)
    }

    /// Há sessão ainda não descartada (gravando OU parada/processando) pertencente a `target`?
    pub fn has_window_session(&self, target: WindowTarget) -> bool {
        self.sessions
            .iter()
            .any(|s| !s.discarded && s.target == DictationTarget::Window(target))
    }

    /// Há qualquer sessão de janela na fila (ativa, parada ou aguardando descarte de hook tardio)?
    pub fn has_window_sessions(&self) -> bool {
        self.sessions
            .iter()
            .any(|s| matches!(s.target, DictationTarget::Window(_)))
    }

    /// Marca sessões da fila pertencentes a `target` como descartadas (preservando a entrada na
    /// fila para que qualquer hook tardio seja consumido com `OK 0` em vez de colar). `true` se
    /// alguma sessão ativa ou parada foi marcada agora.
    pub fn cancel_window(&mut self, target: WindowTarget, now: Instant) -> bool {
        let mut marked = false;
        for s in &mut self.sessions {
            if !s.discarded && s.target == DictationTarget::Window(target) {
                s.discarded = true;
                s.discarded_at = Some(now);
                s.selection = None;
                s.stopped.get_or_insert(now);
                marked = true;
            }
        }
        marked
    }

    /// Remove completamente as sessões de `target` (quando o Handy não iniciou ou já confirmou
    /// término sem fala e nenhum hook vai chegar).
    pub fn drop_window(&mut self, target: WindowTarget) -> bool {
        let before = self.sessions.len();
        self.sessions
            .retain(|s| s.target != DictationTarget::Window(target));
        self.sessions.len() != before
    }

    /// Toggle de parada: marca a sessão mais recente ainda gravando e descarta as paradas mais
    /// antigas que ainda esperam texto. O pipeline do Handy é sequencial (um toggle durante o
    /// processamento só vale depois dele), então uma parada antiga que sobrou nunca vai receber
    /// texto: o Handy não chama o hook com transcrição vazia (`transcription_hook.rs:23`), e
    /// ela casaria com o texto desta sessão. `false` se nenhuma estava gravando.
    pub fn stopped(&mut self, now: Instant) -> bool {
        self.prune_expired(now);
        let Some(index) = self.sessions.iter().rposition(|s| s.stopped.is_none()) else {
            return false;
        };
        self.sessions[index].stopped = Some(now);
        let mut i = 0;
        self.sessions.retain(|s| {
            // Descartes recentes ficam para absorver o hook tardio (expiram em `prune_expired`).
            let keep = i >= index || s.stopped.is_none() || s.discarded;
            i += 1;
            keep
        });
        true
    }

    /// Texto chegou pelo hook: a sessão parada mais antiga com idade ≤ 90 s.
    /// As vencidas são descartadas no caminho.
    pub fn take_for_hook(&mut self, now: Instant) -> Option<DictationMode> {
        self.take_voice_session_for_hook(now).map(|s| s.mode)
    }

    /// Como [`SessionQueue::take_for_hook`], com o instante em que a sessão começou (o `now`
    /// do [`SessionQueue::push`]): quem guarda algo por sessão o encontra por ele.
    pub fn take_session_for_hook(&mut self, now: Instant) -> Option<(DictationMode, Instant)> {
        self.take_voice_session_for_hook(now)
            .map(|s| (s.mode, s.started))
    }

    /// Como [`SessionQueue::take_session_for_hook`], entregando também a seleção e o destino.
    /// Sessões vencidas e suas seleções saem da memória aqui. Para sessões com destino de janela,
    /// se não houver sessão parada na fila mas houver uma gravação ativa de janela, ela é consumida
    /// com `ended_by_handy = true` (o próprio Handy encerrou a gravação).
    pub fn take_voice_session_for_hook(&mut self, now: Instant) -> Option<TakenSession> {
        self.prune_expired(now);
        let (index, ended_by_handy) = match self.sessions.iter().position(|s| s.stopped.is_some()) {
            Some(index) => (index, false),
            None => (
                self.sessions
                    .iter()
                    .position(|s| matches!(s.target, DictationTarget::Window(_)))?,
                true,
            ),
        };
        self.sessions.remove(index).map(|s| TakenSession {
            mode: s.mode,
            started: s.started,
            selection: s.selection,
            target: s.target,
            ended_by_handy,
            discarded: s.discarded,
        })
    }

    /// `cancel` do Handy: ele cancela a gravação e o processamento em andamento, então nenhum
    /// texto pendente vai chegar. Descarta todas as sessões e devolve quantas eram.
    pub fn cancel(&mut self) -> usize {
        let n = self.sessions.len();
        self.sessions.clear();
        n
    }

    /// `resync` ou Handy reiniciado: nada pendente é confiável.
    pub fn clear(&mut self) {
        self.sessions.clear();
    }

    /// Há uma sessão gravando agora?
    pub fn recording(&self) -> bool {
        self.sessions.iter().any(|s| s.stopped.is_none())
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Instante de início da sessão mais antiga (diagnóstico).
    pub fn oldest_start(&self) -> Option<Instant> {
        self.sessions.front().map(|s| s.started)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(id: &str) -> DictationMode {
        DictationMode::parse(id).expect("modo")
    }

    fn errors(c: &DictationConfig) -> Vec<String> {
        let mut e = Vec::new();
        c.validate(&mut e);
        e
    }

    #[test]
    fn defaults_are_valid_and_resolve_builtin_modes() {
        let c = DictationConfig::default();
        assert!(errors(&c).is_empty(), "{:?}", errors(&c));
        let normal = c.mode(DictationMode::Plain).expect("normal");
        assert_eq!(normal.style, Style::Raw);
        assert!(!normal.needs_rewrite());
        let topicos = c.mode(mode("topicos")).expect("tópicos");
        assert_eq!(topicos.style, Style::Topicos);
        assert_eq!(topicos.provider.as_deref(), Some("chatgpt"));
        assert_eq!(topicos.instruction, Style::Topicos.instruction());
        assert!(c.mode(mode("inexistente")).is_none());
        assert!(
            !c.mode(DictationMode::PostProcess)
                .expect("handy")
                .needs_rewrite()
        );
        // Embutido: a assinatura ChatGPT, sem consentimento declarado (vale o aceite do login).
        let p = c.provider("chatgpt").expect("embutido");
        assert_eq!(p.kind, ProviderKind::Chatgpt);
        assert!(p.consent.is_none() && !p.is_local());
        // `local` continua embutido só como legado: Ollama em loopback, nunca o padrão.
        let legacy = c.provider("local").expect("legado");
        assert_eq!(legacy.kind, ProviderKind::Ollama);
        assert!(legacy.is_local());
        assert_ne!(c.default_provider, LEGACY_LOCAL_PROVIDER);
        assert_eq!(c.mode_labels().len(), BUILTIN_MODES.len());
    }

    #[test]
    fn chatgpt_consent_reads_only_the_explicit_config_value() {
        let parse = |src: &str| toml::from_str::<DictationConfig>(src).expect("TOML");
        assert_eq!(parse("").chatgpt_consent(), None);
        assert_eq!(
            parse("[providers.chatgpt]\nkind = \"chatgpt\"\n").chatgpt_consent(),
            None
        );
        assert_eq!(
            parse("[providers.chatgpt]\nkind = \"chatgpt\"\nconsent = true\n").chatgpt_consent(),
            Some(true)
        );
        assert_eq!(
            parse("[providers.chatgpt]\nkind = \"chatgpt\"\nconsent = false\n").chatgpt_consent(),
            Some(false)
        );
    }

    #[test]
    fn parses_full_dictation_section() {
        let src = r#"
            default_mode = "corrigido"
            terminal_apps = ["org.kde.konsole"]
            glossary = ["KWallet", "Wayland"]

            [providers.local]
            kind = "ollama"
            base_url = "http://127.0.0.1:11434"
            model = "qwen2.5:7b"

            [providers.nuvem]
            kind = "openai_compatible"
            base_url = "https://api.openai.com/v1"
            model = "gpt-x"
            secret = "openai"
            consent = true

            [[modes]]
            id = "profissional"
            provider = "nuvem"

            [[modes]]
            id = "ingles"
            label = "Inglês"
            instruction = "Traduza para inglês."
        "#;
        let c: DictationConfig = toml::from_str(src).expect("toml");
        assert!(errors(&c).is_empty(), "{:?}", errors(&c));
        assert_eq!(c.default_mode, mode("corrigido"));
        let pro = c.mode(mode("profissional")).expect("pro");
        assert_eq!(pro.provider.as_deref(), Some("nuvem"));
        assert_eq!(pro.style, Style::Profissional);
        let en = c.mode(mode("ingles")).expect("custom");
        assert_eq!(en.style, Style::Custom);
        assert_eq!(en.instruction, "Traduza para inglês.");
        assert_eq!(
            c.provider("local").map(|p| p.model),
            Some("qwen2.5:7b".into())
        );
        assert!(
            c.mode_labels()
                .contains(&("ingles".into(), "Inglês".into()))
        );
    }

    #[test]
    fn chatgpt_kind_has_fixed_base_optional_model_and_no_secret() {
        let parse = |body: &str| {
            let src = format!("[providers.assinatura]\nkind = \"chatgpt\"\n{body}");
            let c: DictationConfig = toml::from_str(&src).expect("toml");
            (errors(&c), c)
        };
        let (errs, c) = parse("consent = true\n");
        assert!(errs.is_empty(), "{errs:?}");
        let p = c.provider("assinatura").expect("declarado");
        assert!(!p.is_local());
        assert_eq!(p.effective_base_url(), CHATGPT_BASE_URL);
        assert!(p.model.is_empty());
        assert!(parse("consent = true\nmodel = \"gpt-x-mini\"\nbase_url = \"https://api.openai.com/v1/\"\n").0.is_empty());
        // Sem `consent`: válido (o aceite pode vir do login); `false` explícito também.
        let (errs, c) = parse("");
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(c.provider("assinatura").expect("x").consent, None);
        let (errs, c) = parse("consent = false\n");
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(c.provider("assinatura").expect("x").consent, Some(false));
        assert_eq!(parse("consent = true\nsecret = \"x\"\n").0.len(), 1);
        assert_eq!(
            parse("consent = true\nbase_url = \"https://chatgpt.com/backend-api\"\n")
                .0
                .len(),
            1
        );
        assert_eq!(parse("consent = true\nmodel = \"a b\"\n").0.len(), 1);
        // Os outros tipos continuam exigindo base_url e model.
        let c: DictationConfig =
            toml::from_str("[providers.x]\nkind = \"ollama\"\n").expect("toml");
        assert_eq!(
            errors(&c).len(),
            3,
            "url, consentimento e modelo: {:?}",
            errors(&c)
        );
    }

    #[test]
    fn rejects_remote_without_consent_plain_http_and_keys_in_config() {
        let remote = |url: &str, consent: bool, secret: Option<&str>| {
            let mut c = DictationConfig::default();
            c.providers.insert(
                "x".into(),
                ProviderConfig {
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: url.into(),
                    model: "m".into(),
                    secret: secret.map(String::from),
                    consent: Some(consent),
                },
            );
            errors(&c)
        };
        assert!(remote("https://api.groq.com/openai/v1", true, Some("groq")).is_empty());
        assert_eq!(
            remote("https://api.groq.com/openai/v1", false, None).len(),
            1
        );
        assert_eq!(remote("http://example.com/v1", true, None).len(), 1);
        assert_eq!(remote("ftp://x", true, None).len(), 1);
        assert_eq!(remote("https://user:pw@example.com", true, None).len(), 1);
        assert_eq!(
            remote("https://api.openai.com/v1", true, Some("sk-proj-abc")).len(),
            1
        );
        assert_eq!(
            remote("https://a.b", true, Some("nome com espaço")).len(),
            1
        );
        // Loopback em todas as grafias.
        for url in [
            "http://localhost:11434",
            "http://127.0.0.5",
            "http://[::1]:8080/v1",
        ] {
            assert!(remote(url, false, None).is_empty(), "{url}");
        }
    }

    #[test]
    fn rejects_bad_modes() {
        let with = |m: ModeConfig| {
            let mut c = DictationConfig::default();
            c.modes.push(m);
            errors(&c)
        };
        let base = ModeConfig {
            id: "meu".into(),
            label: None,
            provider: None,
            instruction: Some("Faça X.".into()),
        };
        assert!(with(base.clone()).is_empty());
        for bad in ["raw", "normal", "plain", "post_process", "Meu", ""] {
            assert!(
                !with(ModeConfig {
                    id: bad.into(),
                    ..base.clone()
                })
                .is_empty(),
                "{bad}"
            );
        }
        assert!(
            !with(ModeConfig {
                instruction: None,
                ..base.clone()
            })
            .is_empty()
        );
        assert!(
            !with(ModeConfig {
                instruction: Some("x".repeat(MAX_INSTRUCTION_BYTES + 1)),
                ..base.clone()
            })
            .is_empty()
        );
        assert!(
            !with(ModeConfig {
                provider: Some("sumiu".into()),
                ..base.clone()
            })
            .is_empty()
        );
        // Modo pronto pode mudar só o provedor, sem instrução.
        assert!(
            with(ModeConfig {
                id: "corrigido".into(),
                instruction: None,
                ..base.clone()
            })
            .is_empty()
        );
        let twice = DictationConfig {
            modes: vec![base.clone(), base],
            ..DictationConfig::default()
        };
        assert_eq!(errors(&twice).len(), 1);
        let mut c = DictationConfig {
            default_mode: mode("fantasma"),
            ..DictationConfig::default()
        };
        assert_eq!(errors(&c).len(), 1);
        c.default_mode = DictationMode::Plain;
        c.default_provider = "sumiu".into();
        assert_eq!(errors(&c).len(), 1);
    }

    #[test]
    fn user_mode_with_a_now_builtin_id_stays_custom_and_alias_yields() {
        let toml = r#"
            [[modes]]
            id = "natural"
            label = "Meu natural"
            instruction = "Traduza para o inglês."

            [[modes]]
            id = "corrigido"
            instruction = "Corrija."

            [[modes]]
            id = "conciso"
            label = "Só o rótulo"
        "#;
        let c: DictationConfig = toml::from_str(toml).expect("toml");
        let mut errs = Vec::new();
        c.validate(&mut errs);
        assert!(errs.is_empty(), "{errs:?}");
        let natural = c.mode(mode("natural")).expect("natural");
        assert_eq!(natural.style, Style::Custom);
        assert_eq!(natural.instruction, "Traduza para o inglês.");
        // O alias cede ao id explícito.
        assert_eq!(c.mode(mode("corrigido")), Some(natural));
        // Sem instrução, é só o rótulo do pronto.
        assert_eq!(
            c.mode(mode("conciso")).map(|m| m.style),
            Some(Style::Conciso)
        );
        let w = c.warnings();
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("`natural`") && w[1].contains("corrigido"));
        // Sem conflito, sem aviso; o corrigido sozinho continua o natural pronto.
        let old: DictationConfig = toml::from_str(
            r#"
            [[modes]]
            id = "corrigido"
            instruction = "Corrija."
        "#,
        )
        .expect("toml");
        assert!(old.warnings().is_empty());
        assert_eq!(
            old.mode(mode("natural")).map(|m| m.style),
            Some(Style::Natural)
        );
        // O mesmo id duas vezes continua erro.
        let twice: DictationConfig = toml::from_str(
            r#"
            [[modes]]
            id = "natural"
            [[modes]]
            id = "natural"
        "#,
        )
        .expect("toml");
        let mut errs = Vec::new();
        twice.validate(&mut errs);
        assert_eq!(errs.len(), 1, "{errs:?}");
    }

    #[test]
    fn old_config_with_builtin_local_provider_still_validates() {
        // Config de antes do lote F3: o `local` era embutido e não precisava de bloco.
        let src = r#"
            default_provider = "local"
            default_mode = "corrigido"

            [[modes]]
            id = "profissional"
            provider = "local"
        "#;
        let c: DictationConfig = toml::from_str(src).expect("toml");
        assert!(errors(&c).is_empty(), "{:?}", errors(&c));
        let spec = c.mode(mode("profissional")).expect("modo");
        assert_eq!(spec.provider.as_deref(), Some("local"));
        let p = c.provider("local").expect("legado");
        assert_eq!(p, ProviderConfig::local_ollama());
        // Um bloco `[providers.local]` declarado continua vencendo o legado.
        let c: DictationConfig = toml::from_str(
            "default_provider = \"local\"\n[providers.local]\nkind = \"ollama\"\n\
             base_url = \"http://127.0.0.1:1234\"\nmodel = \"outro\"\n",
        )
        .expect("toml");
        assert!(errors(&c).is_empty(), "{:?}", errors(&c));
        assert_eq!(c.provider("local").map(|p| p.model), Some("outro".into()));
    }

    #[test]
    fn session_queue_is_fifo_by_stop_and_expires() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut q = SessionQueue::new();
        assert_eq!(q.take_for_hook(t0), None);
        q.push(mode("corrigido"), t0);
        assert!(q.recording());
        // Ainda gravando: o texto do hook não é desta sessão.
        assert_eq!(q.take_for_hook(t0 + s(1)), None);
        assert!(q.stopped(t0 + s(2)));
        // Gravando a próxima enquanto o texto da anterior não chegou: cada um com o seu modo.
        q.push(mode("topicos"), t0 + s(3));
        assert_eq!(q.take_for_hook(t0 + s(4)), Some(mode("corrigido")));
        assert!(q.stopped(t0 + s(5)));
        assert!(!q.stopped(t0 + s(6)), "nada gravando");
        assert_eq!(q.take_for_hook(t0 + s(7)), Some(mode("topicos")));
        assert!(q.is_empty());

        // Idade > 90 s desde a parada: descartada.
        q.push(mode("corrigido"), t0);
        q.stopped(t0 + s(1));
        assert_eq!(
            q.take_for_hook(t0 + s(1) + SESSION_MAX_AGE),
            Some(mode("corrigido"))
        );
        q.push(mode("corrigido"), t0);
        q.stopped(t0 + s(1));
        assert_eq!(
            q.take_for_hook(t0 + s(2) + SESSION_MAX_AGE),
            None,
            "vencida"
        );
        assert!(q.is_empty());
    }

    #[test]
    fn session_queue_caps_and_cancels() {
        let t0 = Instant::now();
        let mut q = SessionQueue::new();
        // Início sem parada (o toggle de parada nunca chegou): a fila tem teto.
        for (i, id) in ["a", "b", "c", "d", "e"].iter().enumerate() {
            q.push(mode(id), t0 + Duration::from_millis(i as u64));
        }
        assert_eq!(q.len(), MAX_SESSIONS);
        assert_eq!(q.oldest_start(), Some(t0 + Duration::from_millis(1)));
        // Cancelar descarta tudo: o Handy cancela gravação e processamento.
        assert_eq!(q.cancel(), MAX_SESSIONS);
        assert!(!q.recording());
        assert_eq!(q.take_for_hook(t0), None);
        q.push(mode("f"), t0);
        q.stopped(t0);
        q.push(mode("g"), t0);
        assert_eq!(q.cancel(), 2);
        q.push(mode("h"), t0);
        q.clear();
        assert!(q.is_empty());
        assert_eq!(q.cancel(), 0);
    }

    #[test]
    fn orphan_stopped_session_never_takes_the_next_text() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut q = SessionQueue::new();
        // Ditado "corrigido" sem fala: o Handy não chama o hook e a sessão sobra.
        q.push(mode("corrigido"), t0);
        assert!(q.stopped(t0 + s(1)));
        // O próximo ditado (normal) para: a parada órfã sai.
        q.push(mode("normal"), t0 + s(2));
        assert!(q.stopped(t0 + s(3)));
        assert_eq!(q.len(), 1);
        assert_eq!(q.take_for_hook(t0 + s(4)), Some(mode("normal")));
        assert_eq!(
            q.take_for_hook(t0 + s(5)),
            None,
            "sem sessão: texto intacto"
        );
        // Uma gravação ainda aberta mais antiga não é parada nem descartada.
        q.push(mode("a"), t0);
        q.push(mode("b"), t0);
        assert!(q.stopped(t0 + s(1)));
        assert!(q.recording(), "a continua gravando");
        assert_eq!(q.len(), 2);
    }

    #[test]
    fn voice_edit_mode_resolves_in_config_with_label_and_provider() {
        let c = DictationConfig::default();
        let edit = DictationMode::voice_edit();
        assert_eq!(edit, mode("editar"));
        assert!(edit.is_voice_edit());
        assert!(!DictationMode::Plain.is_voice_edit());
        assert!(!mode("natural").is_voice_edit());

        let spec = c.mode(edit).expect("modo editar pronto");
        assert_eq!(spec.id, "editar");
        assert_eq!(spec.style, Style::Text(crate::action::TextAiOp::Custom));
        assert_eq!(spec.provider.as_deref(), Some(DEFAULT_PROVIDER));
        assert!(spec.needs_rewrite());
        assert!(
            c.mode_labels()
                .contains(&("editar".into(), "Editar por voz".into()))
        );

        let custom: DictationConfig = toml::from_str(
            r#"
            [providers.nuvem]
            kind = "openai_compatible"
            base_url = "https://api.example.com/v1"
            model = "gpt-x"
            consent = true

            [[modes]]
            id = "editar"
            provider = "nuvem"
        "#,
        )
        .expect("toml");
        assert!(errors(&custom).is_empty(), "{:?}", errors(&custom));
        let spec = custom.mode(edit).expect("editar com provedor próprio");
        assert_eq!(spec.provider.as_deref(), Some("nuvem"));
        assert_eq!(spec.style, Style::Text(crate::action::TextAiOp::Custom));
    }

    #[test]
    fn voice_edit_session_stores_and_releases_selection() {
        use std::sync::Arc;
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut q = SessionQueue::new();

        // Consumo normal: a seleção volta com a sessão e sai da fila.
        let text: Arc<str> = "texto selecionado".into();
        let weak = Arc::downgrade(&text);
        q.push_with_selection(
            DictationMode::voice_edit(),
            t0,
            Some(VoiceSelection {
                text,
                app_id: Some("org.kde.kate".into()),
                window_id: Some("win-1".into()),
                focus_at: 7,
                session_at: 0,
            }),
        );
        assert_eq!(q.active_mode(), Some(DictationMode::voice_edit()));
        assert!(q.stopped(t0 + s(1)));
        assert_eq!(q.active_mode(), None);
        let taken = q.take_voice_session_for_hook(t0 + s(2)).expect("sessão");
        assert_eq!(taken.mode, DictationMode::voice_edit());
        let sel = taken.selection.expect("seleção");
        assert_eq!(&*sel.text, "texto selecionado");
        assert_eq!(sel.app_id.as_deref(), Some("org.kde.kate"));
        assert_eq!(sel.focus_at, 7);
        // Debug nunca vaza o texto selecionado.
        assert!(!format!("{sel:?}").contains("texto selecionado"));
        drop(sel);
        assert!(weak.upgrade().is_none(), "saiu da memória ao terminar");

        // Cancelamento libera a seleção.
        let text: Arc<str> = "cancelada".into();
        let weak = Arc::downgrade(&text);
        q.push_with_selection(
            DictationMode::voice_edit(),
            t0,
            Some(VoiceSelection {
                text,
                app_id: None,
                window_id: None,
                focus_at: 1,
                session_at: 0,
            }),
        );
        assert_eq!(q.cancel(), 1);
        assert!(weak.upgrade().is_none(), "saiu da memória no cancelamento");

        // Prazo vencido (> 90 s) libera a seleção.
        let text: Arc<str> = "vencida".into();
        let weak = Arc::downgrade(&text);
        q.push_with_selection(
            DictationMode::voice_edit(),
            t0,
            Some(VoiceSelection {
                text,
                app_id: None,
                window_id: None,
                focus_at: 2,
                session_at: 0,
            }),
        );
        q.stopped(t0 + s(1));
        assert!(
            q.take_voice_session_for_hook(t0 + s(2) + SESSION_MAX_AGE)
                .is_none()
        );
        assert!(weak.upgrade().is_none(), "saiu da memória no prazo");

        // Sessão órfã descartada pela parada da próxima libera a seleção.
        let text: Arc<str> = "orfa".into();
        let weak = Arc::downgrade(&text);
        q.push_with_selection(
            DictationMode::voice_edit(),
            t0,
            Some(VoiceSelection {
                text,
                app_id: None,
                window_id: None,
                focus_at: 3,
                session_at: 0,
            }),
        );
        q.stopped(t0 + s(1));
        q.push(mode("normal"), t0 + s(2));
        q.stopped(t0 + s(3));
        assert!(
            weak.upgrade().is_none(),
            "saiu da memória ao descartar órfã"
        );
    }

    #[test]
    fn voice_edit_expired_selection_is_pruned_on_push_and_stopped() {
        use std::sync::Arc;
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut q = SessionQueue::new();

        // Sessão parada vencida sai da memória no próximo push, mesmo com fila abaixo do limite.
        let text: Arc<str> = "vencida no push".into();
        let weak = Arc::downgrade(&text);
        q.push_with_selection(
            DictationMode::voice_edit(),
            t0,
            Some(VoiceSelection {
                text,
                app_id: None,
                window_id: None,
                focus_at: 10,
                session_at: 0,
            }),
        );
        assert!(q.stopped(t0 + s(1)));
        q.push_with_selection(mode("normal"), t0 + s(2) + SESSION_MAX_AGE, None);
        assert!(
            weak.upgrade().is_none(),
            "seleção vencida deve sair da memória no push_with_selection"
        );
        assert_eq!(q.len(), 1);
        q.clear();

        // Sessão parada vencida também sai da memória em stopped(), mesmo sem gravação ativa.
        let text: Arc<str> = "vencida no stopped".into();
        let weak = Arc::downgrade(&text);
        q.push_with_selection(
            DictationMode::voice_edit(),
            t0,
            Some(VoiceSelection {
                text,
                app_id: None,
                window_id: None,
                focus_at: 11,
                session_at: 0,
            }),
        );
        assert!(q.stopped(t0 + s(1)));
        assert!(!q.stopped(t0 + s(2) + SESSION_MAX_AGE));
        assert!(
            weak.upgrade().is_none(),
            "seleção vencida deve sair da memória em stopped()"
        );
        assert!(q.is_empty());
    }

    #[test]
    fn voice_card_discard_has_a_short_grace_and_survives_a_new_start() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let cancelled = WindowTarget {
            window_id: 7,
            generation: 1,
        };

        // 1. O descarte não engole um ditado feito direto no Handy depois do prazo curto.
        let mut q = SessionQueue::new();
        q.push_with_target(
            DictationMode::Plain,
            t0,
            None,
            DictationTarget::Window(cancelled),
        );
        assert!(q.stopped(t0 + s(1)));
        assert!(q.cancel_window(cancelled, t0 + s(2)));
        assert_eq!(
            q.take_voice_session_for_hook(t0 + s(2) + DISCARD_GRACE + s(1)),
            None,
            "o hook seguinte já não é o do cartão cancelado"
        );
        assert!(q.is_empty(), "o descarte vencido sai da fila");

        // 2. Um novo início pelo ToolBox não apaga o descarte antes do hook tardio.
        let mut q = SessionQueue::new();
        q.push_with_target(
            DictationMode::Plain,
            t0,
            None,
            DictationTarget::Window(cancelled),
        );
        assert!(q.stopped(t0 + s(1)));
        assert!(q.cancel_window(cancelled, t0 + s(2)));
        q.push(mode("normal"), t0 + s(2));
        assert!(q.stopped(t0 + s(2)));
        let late = q
            .take_voice_session_for_hook(t0 + s(3))
            .expect("hook tardio do cartão cancelado");
        assert!(late.discarded);
        assert_eq!(late.target, DictationTarget::Window(cancelled));
        let next = q
            .take_voice_session_for_hook(t0 + s(4))
            .expect("o ditado novo");
        assert!(!next.discarded);
        assert_eq!(next.target, DictationTarget::Paste);
    }

    #[test]
    fn voice_card_dictation_target_delivers_to_window_and_discards_expired_or_stale() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut q = SessionQueue::new();
        let mut reg = WindowTargetRegistry::<&'static str>::new();

        // 1. Destino de janela parado: entrega à janela correta; nada colado (target = Window).
        let target = WindowTarget {
            window_id: 1,
            generation: 1,
        };
        reg.register(target, "previa-1");
        q.push_with_target(
            DictationMode::Plain,
            t0,
            None,
            DictationTarget::Window(target),
        );
        assert_eq!(q.active_target(), Some(DictationTarget::Window(target)));
        assert!(q.stopped(t0 + s(1)));
        assert_eq!(q.active_target(), None);

        let taken = q
            .take_voice_session_for_hook(t0 + s(2))
            .expect("sessão de janela");
        assert_eq!(taken.target, DictationTarget::Window(target));
        assert!(!taken.ended_by_handy);
        assert_eq!(reg.take(target), Some("previa-1"));
        assert_eq!(reg.take(target), None, "entrega é única");

        // 2. Fim pelo próprio Handy (sem stopped prévio): casa sessão de janela ativa e sinaliza.
        let target2 = WindowTarget {
            window_id: 1,
            generation: 2,
        };
        reg.register(target2, "previa-2");
        q.push_with_target(
            DictationMode::Plain,
            t0 + s(3),
            None,
            DictationTarget::Window(target2),
        );
        let taken = q
            .take_voice_session_for_hook(t0 + s(4))
            .expect("fim pelo próprio Handy");
        assert_eq!(taken.target, DictationTarget::Window(target2));
        assert!(taken.ended_by_handy);
        assert_eq!(reg.take(target2), Some("previa-2"));
        assert!(q.is_empty());

        // 3. Sessão de colagem (Paste) ainda gravando continua NÃO casando sem stopped.
        q.push(mode("corrigido"), t0 + s(5));
        assert_eq!(q.take_voice_session_for_hook(t0 + s(6)), None);
        q.clear();

        // 4. Sessão de janela vencida (> SESSION_MAX_AGE desde a parada) mantém classificação de
        //    descarte para que o hook tardio continue devolvendo OK 0 (nunca cola no fluxo comum).
        let expired = WindowTarget {
            window_id: 2,
            generation: 1,
        };
        q.push_with_target(
            DictationMode::Plain,
            t0,
            None,
            DictationTarget::Window(expired),
        );
        assert!(q.stopped(t0 + s(1)));
        let late = q
            .take_voice_session_for_hook(t0 + s(2) + SESSION_MAX_AGE)
            .expect("sessão de janela vencida preservada para descarte");
        assert_eq!(late.target, DictationTarget::Window(expired));
        assert!(
            late.discarded,
            "sessão vencida deve vir marcada para descarte"
        );
        assert!(q.is_empty());

        // 5. Geração antiga ou janela substituída: registro descarta a geração vencida.
        let gen1 = WindowTarget {
            window_id: 3,
            generation: 1,
        };
        let gen2 = WindowTarget {
            window_id: 3,
            generation: 2,
        };
        reg.register(gen1, "antiga");
        reg.register(gen2, "nova");
        assert!(!reg.is_active(gen1));
        assert!(reg.is_active(gen2));
        assert_eq!(reg.take(gen1), None, "geração vencida descartada");
        assert!(
            !reg.unregister(gen1),
            "unregister antigo não apaga geração nova"
        );
        assert_eq!(reg.take(gen2), Some("nova"));

        // 6. cancel_window marca só a sessão daquela janela/geração como descartada e preserva
        //    a classificação até o hook tardio ser consumido (sem afetar uma sessão normal anterior).
        let other = WindowTarget {
            window_id: 4,
            generation: 1,
        };
        q.push(mode("normal"), t0);
        assert!(q.stopped(t0 + s(1)));
        q.push_with_target(
            DictationMode::Plain,
            t0 + s(2),
            None,
            DictationTarget::Window(other),
        );
        assert!(q.has_window_session(other));
        assert!(q.cancel_window(other, t0 + s(2)));
        assert!(!q.has_window_session(other));
        assert!(!q.cancel_window(other, t0 + s(2)));
        let normal = q.take_voice_session_for_hook(t0 + s(3)).expect("normal");
        assert_eq!(normal.target, DictationTarget::Paste);
        assert!(!normal.discarded);
        let discarded = q
            .take_voice_session_for_hook(t0 + s(4))
            .expect("hook tardio da janela cancelada");
        assert_eq!(discarded.target, DictationTarget::Window(other));
        assert!(discarded.discarded);
        assert!(q.is_empty());
    }
}
